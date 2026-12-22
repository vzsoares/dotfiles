// Package attach copies files into ~/.cache/zen/attach and enforces the caps.
// Notes and asks accept only image and diagram types; a cockpit paste takes
// any regular file, so the allowed types are an argument.
package attach

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"
	"unicode/utf8"
)

const (
	MaxFile  = 10 << 20
	MaxCount = 12
	MaxTotal = 25 << 20

	DraftKeep = 14 * 24 * time.Hour
	maxName   = 120
)

const (
	KindImage   = "image"
	KindDiagram = "diagram"
	KindFile    = "file"
)

// ItemTypes are the extensions a note or an ask takes, with their kind.
var ItemTypes = map[string]string{
	".png": KindImage, ".jpg": KindImage, ".jpeg": KindImage, ".gif": KindImage,
	".webp": KindImage, ".svg": KindImage, ".mmd": KindDiagram,
}

// Reason says why a source was refused.
type Reason string

const (
	Missing    Reason = "missing"
	NotRegular Reason = "not a regular file"
	BadType    Reason = "type not allowed"
	TooBig     Reason = "over the per-file cap"
	TooMany    Reason = "over the file count cap"
	TooLarge   Reason = "over the total size cap"
	Unreadable Reason = "unreadable"
	EmptyDir   Reason = "no allowed files in folder"
)

// Error is a refusal naming the file.
type Error struct {
	Name   string
	Reason Reason
	Err    error
}

func (e *Error) Error() string {
	msg := fmt.Sprintf("%s: %s", e.Name, e.Reason)
	switch e.Reason {
	case TooBig:
		msg += fmt.Sprintf(" (%d MiB)", MaxFile>>20)
	case TooMany:
		msg += fmt.Sprintf(" (%d files)", MaxCount)
	case TooLarge:
		msg += fmt.Sprintf(" (%d MiB)", MaxTotal>>20)
	case BadType:
		msg += " (png jpg jpeg gif webp svg mmd)"
	}
	if e.Err != nil && e.Reason == Unreadable {
		msg += ": " + e.Err.Error()
	}
	return msg
}

func (e *Error) Unwrap() error { return e.Err }

// File is a checked source, ready to copy.
type File struct {
	Src   string // resolved path of a regular file
	Name  string // sanitized base name before collision handling
	Kind  string
	Bytes int64
}

// Stored is a copy in the attach folder.
type Stored struct {
	Name, Path, Kind string
	Bytes            int64
}

// Usage is what an item already holds.
type Usage struct {
	Count int
	Bytes int64
}

// Root is the attach folder under home.
func Root(home string) string { return filepath.Join(home, ".cache", "zen", "attach") }

// Resolve checks every source and every cap and touches nothing. types nil
// takes any regular file; otherwise only those extensions (case-insensitive),
// and a folder expands to its allowed files, non-recursive, sorted by name.
func Resolve(paths []string, types map[string]string, have Usage) ([]File, error) {
	var out []File
	for _, p := range paths {
		fs, err := resolveOne(p, types)
		if err != nil {
			return nil, err
		}
		out = append(out, fs...)
	}
	count, total := have.Count, have.Bytes
	for _, f := range out {
		count++
		total += f.Bytes
		switch {
		case count > MaxCount:
			return nil, &Error{Name: f.Name, Reason: TooMany}
		case total > MaxTotal:
			return nil, &Error{Name: f.Name, Reason: TooLarge}
		}
	}
	return out, nil
}

func resolveOne(p string, types map[string]string) ([]File, error) {
	name := filepath.Base(p)
	real, err := filepath.EvalSymlinks(p)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return nil, &Error{Name: name, Reason: Missing, Err: err}
		}
		return nil, &Error{Name: name, Reason: Unreadable, Err: err}
	}
	st, err := os.Stat(real)
	if err != nil {
		return nil, &Error{Name: name, Reason: Unreadable, Err: err}
	}
	if st.IsDir() {
		if types == nil {
			return nil, &Error{Name: name, Reason: NotRegular}
		}
		return resolveDir(real, name, types)
	}
	f, err := checkFile(real, name, st, types)
	if err != nil {
		return nil, err
	}
	return []File{f}, nil
}

func checkFile(real, name string, st os.FileInfo, types map[string]string) (File, error) {
	if !st.Mode().IsRegular() {
		return File{}, &Error{Name: name, Reason: NotRegular}
	}
	kind := KindFile
	if types != nil {
		var ok bool
		if kind, ok = types[strings.ToLower(filepath.Ext(real))]; !ok || types[strings.ToLower(filepath.Ext(name))] != kind {
			return File{}, &Error{Name: name, Reason: BadType}
		}
	}
	if st.Size() > MaxFile {
		return File{}, &Error{Name: name, Reason: TooBig}
	}
	return File{Src: real, Name: SanitizeName(name), Kind: kind, Bytes: st.Size()}, nil
}

func resolveDir(dir, name string, types map[string]string) ([]File, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, &Error{Name: name, Reason: Unreadable, Err: err}
	}
	names := make([]string, 0, len(entries))
	for _, e := range entries {
		if _, ok := types[strings.ToLower(filepath.Ext(e.Name()))]; ok {
			names = append(names, e.Name())
		}
	}
	sort.Strings(names)
	var out []File
	for _, n := range names {
		real, err := filepath.EvalSymlinks(filepath.Join(dir, n))
		if err != nil {
			return nil, &Error{Name: n, Reason: Unreadable, Err: err}
		}
		st, err := os.Stat(real)
		if err != nil {
			return nil, &Error{Name: n, Reason: Unreadable, Err: err}
		}
		if st.IsDir() {
			continue
		}
		f, err := checkFile(real, n, st, types)
		if err != nil {
			return nil, err
		}
		out = append(out, f)
	}
	if len(out) == 0 {
		return nil, &Error{Name: name, Reason: EmptyDir}
	}
	return out, nil
}

// SanitizeName keeps a base name safe as one path element: no separators,
// control characters or leading dots, at most 120 bytes, extension kept.
func SanitizeName(s string) string {
	s = filepath.Base(strings.ReplaceAll(s, "\\", "/"))
	var b strings.Builder
	for _, r := range s {
		switch {
		case r == utf8.RuneError, r < 0x20, r == 0x7f, r == '/', r == '\\', r == ':':
			b.WriteByte('_')
		default:
			b.WriteRune(r)
		}
	}
	s = strings.TrimLeft(b.String(), ". ")
	s = strings.TrimRight(s, " .")
	if s == "" {
		return "file"
	}
	if len(s) > maxName {
		ext := filepath.Ext(s)
		if len(ext) > 16 {
			ext = ""
		}
		stem := s[:maxName-len(ext)]
		for !utf8.ValidString(stem) {
			stem = stem[:len(stem)-1]
		}
		s = stem + ext
	}
	return s
}

// Copy writes files into dir (0700), each 0600, never overwriting: a taken
// name gets -2, -3 before the extension. On failure it removes what it wrote.
func Copy(dir string, files []File) ([]Stored, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	var out []Stored
	for _, f := range files {
		s, err := copyOne(dir, f)
		if err != nil {
			for _, w := range out {
				_ = os.Remove(w.Path)
			}
			_ = os.Remove(dir)
			return nil, err
		}
		out = append(out, s)
	}
	return out, nil
}

func copyOne(dir string, f File) (Stored, error) {
	ext := filepath.Ext(f.Name)
	stem := strings.TrimSuffix(f.Name, ext)
	src, err := os.Open(f.Src)
	if err != nil {
		return Stored{}, &Error{Name: f.Name, Reason: Unreadable, Err: err}
	}
	defer src.Close()
	for n := 1; ; n++ {
		name := f.Name
		if n > 1 {
			name = fmt.Sprintf("%s-%d%s", stem, n, ext)
		}
		path := filepath.Join(dir, name)
		dst, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
		if errors.Is(err, os.ErrExist) {
			continue
		}
		if err != nil {
			return Stored{}, err
		}
		written, err := io.Copy(dst, io.LimitReader(src, MaxFile+1))
		if cerr := dst.Close(); err == nil {
			err = cerr
		}
		if err == nil && written > MaxFile {
			err = &Error{Name: f.Name, Reason: TooBig}
		}
		if err != nil {
			_ = os.Remove(path)
			return Stored{}, err
		}
		return Stored{Name: name, Path: path, Kind: f.Kind, Bytes: written}, nil
	}
}

var ownerRE = regexp.MustCompile(`^(d[A-Za-z0-9_-]+\.(g|g?[0-9]+)|n[0-9]+)$`)

// OwnerDir is the folder of one owner key (d1399.1, n12) under root.
func OwnerDir(root, owner string) (string, error) {
	if !ownerRE.MatchString(owner) {
		return "", fmt.Errorf("bad attach owner %q", owner)
	}
	return filepath.Join(root, owner), nil
}

// RemoveStored deletes the stored paths of one owner's rows. Only a regular
// file directly inside an attach/<owner>/ folder for that same owner goes;
// any other path is left alone. The owner folder goes too once empty.
func RemoveStored(owner string, paths []string) {
	if _, err := OwnerDir("", owner); err != nil {
		return
	}
	for _, p := range paths {
		dir := filepath.Dir(p)
		if !filepath.IsAbs(p) || filepath.Clean(p) != p || filepath.Base(dir) != owner ||
			filepath.Base(filepath.Dir(dir)) != "attach" {
			continue
		}
		if st, err := os.Lstat(dir); err != nil || !st.IsDir() {
			continue
		}
		if st, err := os.Lstat(p); err != nil || !st.Mode().IsRegular() {
			continue
		}
		_ = os.Remove(p)
		_ = os.Remove(dir)
	}
}

var draftRE = regexp.MustCompile(`^(\d{8}-\d{6})-\d+$`)

const draftStamp = "20060102-150405"

// NewDraft makes draft/<yyyymmdd-hhmmss>-<n>/ under root and returns it.
func NewDraft(root string, now time.Time) (string, error) {
	base := filepath.Join(root, "draft")
	if err := os.MkdirAll(base, 0o700); err != nil {
		return "", err
	}
	stamp := now.Format(draftStamp)
	for n := 1; ; n++ {
		dir := filepath.Join(base, fmt.Sprintf("%s-%d", stamp, n))
		err := os.Mkdir(dir, 0o700)
		if err == nil {
			return dir, nil
		}
		if !errors.Is(err, os.ErrExist) {
			return "", err
		}
	}
}

// PruneDrafts removes draft folders older than DraftKeep by the time in
// their name; anything else under root is left alone. Returns the count.
func PruneDrafts(root string, now time.Time) (int, error) {
	base := filepath.Join(root, "draft")
	entries, err := os.ReadDir(base)
	if errors.Is(err, os.ErrNotExist) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	removed := 0
	for _, e := range entries {
		m := draftRE.FindStringSubmatch(e.Name())
		if m == nil || e.Type()&os.ModeSymlink != 0 || !e.IsDir() {
			continue
		}
		at, err := time.ParseInLocation(draftStamp, m[1], now.Location())
		if err != nil || now.Sub(at) <= DraftKeep {
			continue
		}
		if err := os.RemoveAll(filepath.Join(base, e.Name())); err != nil {
			return removed, err
		}
		removed++
	}
	return removed, nil
}

// Used is what dir already holds (regular files only, non-recursive), for a
// folder with no table behind it such as a paste draft. A missing dir is empty.
func Used(dir string) (Usage, error) {
	entries, err := os.ReadDir(dir)
	if errors.Is(err, os.ErrNotExist) {
		return Usage{}, nil
	}
	if err != nil {
		return Usage{}, err
	}
	var u Usage
	for _, e := range entries {
		info, err := e.Info()
		if err != nil || !info.Mode().IsRegular() {
			continue
		}
		u.Count++
		u.Bytes += info.Size()
	}
	return u, nil
}
