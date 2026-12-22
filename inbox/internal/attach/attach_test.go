package attach

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func write(t *testing.T, path string, n int) string {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, bytes.Repeat([]byte("x"), n), 0o644); err != nil {
		t.Fatal(err)
	}
	return path
}

func reason(t *testing.T, err error) Reason {
	t.Helper()
	var ae *Error
	if !errors.As(err, &ae) {
		t.Fatalf("not an *Error: %v", err)
	}
	return ae.Reason
}

func TestResolveTypesAndMissing(t *testing.T) {
	d := t.TempDir()
	png := write(t, filepath.Join(d, "a.PNG"), 5)
	txt := write(t, filepath.Join(d, "a.txt"), 5)
	if fs, err := Resolve([]string{png}, ItemTypes, Usage{}); err != nil || fs[0].Kind != KindImage {
		t.Fatalf("%v %v", fs, err)
	}
	_, err := Resolve([]string{txt}, ItemTypes, Usage{})
	if reason(t, err) != BadType || !strings.Contains(err.Error(), "a.txt") {
		t.Fatalf("%v", err)
	}
	if fs, err := Resolve([]string{txt}, nil, Usage{}); err != nil || fs[0].Kind != KindFile {
		t.Fatalf("paste takes any file: %v %v", fs, err)
	}
	if _, err := Resolve([]string{filepath.Join(d, "nope.png")}, ItemTypes, Usage{}); reason(t, err) != Missing {
		t.Fatal(err)
	}
	if _, err := Resolve([]string{d}, nil, Usage{}); reason(t, err) != NotRegular {
		t.Fatalf("a paste refuses folders: %v", err)
	}
}

func TestResolveCaps(t *testing.T) {
	d := t.TempDir()
	if _, err := Resolve([]string{write(t, filepath.Join(d, "ok.png"), MaxFile)}, ItemTypes, Usage{}); err != nil {
		t.Fatalf("exactly the cap: %v", err)
	}
	_, err := Resolve([]string{write(t, filepath.Join(d, "big.png"), MaxFile+1)}, ItemTypes, Usage{})
	if reason(t, err) != TooBig || !strings.Contains(err.Error(), "big.png") {
		t.Fatalf("%v", err)
	}
	var many []string
	for i := 0; i < MaxCount+1; i++ {
		many = append(many, write(t, filepath.Join(d, "m", string(rune('a'+i))+".png"), 1))
	}
	if _, err := Resolve(many[:MaxCount], ItemTypes, Usage{}); err != nil {
		t.Fatalf("12 files: %v", err)
	}
	if _, err := Resolve(many, ItemTypes, Usage{}); reason(t, err) != TooMany {
		t.Fatalf("13 files: %v", err)
	}
	if _, err := Resolve(many[:2], ItemTypes, Usage{Count: MaxCount - 1}); reason(t, err) != TooMany {
		t.Fatalf("held plus new: %v", err)
	}
	var three []string
	for i := 0; i < 3; i++ {
		three = append(three, write(t, filepath.Join(d, "t", string(rune('a'+i))+".png"), MaxFile))
	}
	if _, err := Resolve(three[:2], ItemTypes, Usage{}); err != nil {
		t.Fatalf("20 MiB: %v", err)
	}
	if _, err := Resolve(three, ItemTypes, Usage{}); reason(t, err) != TooLarge {
		t.Fatalf("30 MiB: %v", err)
	}
	if _, err := Resolve(three[:1], ItemTypes, Usage{Bytes: MaxTotal - MaxFile + 1}); reason(t, err) != TooLarge {
		t.Fatalf("held plus new bytes: %v", err)
	}
}

func TestFolderExpansion(t *testing.T) {
	d := t.TempDir()
	write(t, filepath.Join(d, "f", "b.png"), 1)
	write(t, filepath.Join(d, "f", "a.mmd"), 1)
	write(t, filepath.Join(d, "f", "notes.txt"), 1)
	write(t, filepath.Join(d, "f", "sub", "deep.png"), 1)
	fs, err := Resolve([]string{filepath.Join(d, "f")}, ItemTypes, Usage{})
	if err != nil || len(fs) != 2 || fs[0].Name != "a.mmd" || fs[0].Kind != KindDiagram || fs[1].Name != "b.png" {
		t.Fatalf("%+v %v", fs, err)
	}
	if err := os.MkdirAll(filepath.Join(d, "empty"), 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := Resolve([]string{filepath.Join(d, "empty")}, ItemTypes, Usage{}); reason(t, err) != EmptyDir {
		t.Fatal(err)
	}
}

func TestSymlinkSourceIsResolvedAndMustBeRegular(t *testing.T) {
	d := t.TempDir()
	real := write(t, filepath.Join(d, "real.png"), 3)
	link := filepath.Join(d, "link.png")
	if err := os.Symlink(real, link); err != nil {
		t.Fatal(err)
	}
	fs, err := Resolve([]string{link}, ItemTypes, Usage{})
	if err != nil || fs[0].Src != mustReal(t, real) {
		t.Fatalf("%+v %v", fs, err)
	}
	dangling := filepath.Join(d, "dangling.png")
	if err := os.Symlink(filepath.Join(d, "gone"), dangling); err != nil {
		t.Fatal(err)
	}
	if _, err := Resolve([]string{dangling}, ItemTypes, Usage{}); reason(t, err) != Missing {
		t.Fatal(err)
	}
	if _, err := Resolve([]string{"/dev/null"}, nil, Usage{}); reason(t, err) != NotRegular {
		t.Fatal(err)
	}
}

func mustReal(t *testing.T, p string) string {
	t.Helper()
	r, err := filepath.EvalSymlinks(p)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestCopyModesCollisionAndContent(t *testing.T) {
	d := t.TempDir()
	a := write(t, filepath.Join(d, "one", "shot.png"), 4)
	b := write(t, filepath.Join(d, "two", "shot.png"), 7)
	fs, err := Resolve([]string{a, b}, ItemTypes, Usage{})
	if err != nil {
		t.Fatal(err)
	}
	dir := filepath.Join(d, "attach", "n1")
	st, err := Copy(dir, fs)
	if err != nil {
		t.Fatal(err)
	}
	if st[0].Name != "shot.png" || st[1].Name != "shot-2.png" || st[0].Bytes != 4 || st[1].Bytes != 7 {
		t.Fatalf("%+v", st)
	}
	more, err := Copy(dir, fs[:1])
	if err != nil || more[0].Name != "shot-3.png" {
		t.Fatalf("%+v %v", more, err)
	}
	if info, _ := os.Stat(dir); info.Mode().Perm() != 0o700 {
		t.Fatalf("dir %v", info.Mode())
	}
	for _, s := range st {
		info, err := os.Lstat(s.Path)
		if err != nil || info.Mode().Perm() != 0o600 || !info.Mode().IsRegular() {
			t.Fatalf("%s: %v %v", s.Path, info, err)
		}
	}
	if err := os.WriteFile(a, []byte("changed"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got, _ := os.ReadFile(st[0].Path); string(got) != "xxxx" {
		t.Fatalf("a copy, not a link: %q", got)
	}
}

func TestSanitizeName(t *testing.T) {
	long := strings.Repeat("é", 100) + ".png"
	for in, want := range map[string]string{
		"list-before.png": "list-before.png",
		"my shot (1).png": "my shot (1).png",
		"naïve 図.png":     "naïve 図.png",
		"../../etc/pass":  "pass",
		".hidden":         "hidden",
		"a\x00b\nc.png":   "a_b_c.png",
		"":                "file",
		"..":              "file",
		"a:b.png":         "a_b.png",
	} {
		if got := SanitizeName(in); got != want {
			t.Errorf("%q: %q, want %q", in, got, want)
		}
	}
	got := SanitizeName(long)
	if len(got) > maxName || !strings.HasSuffix(got, ".png") || !strings.Contains(got, "é") {
		t.Fatalf("%q %d", got, len(got))
	}
}

func TestRemoveStoredOnlyTouchesTheOwnersFolder(t *testing.T) {
	base := t.TempDir()
	root := filepath.Join(base, "attach")
	mine := write(t, filepath.Join(root, "d7.1", "a.png"), 1)
	sib := write(t, filepath.Join(root, "d7.1", "unlisted.png"), 1)
	other := write(t, filepath.Join(root, "n1", "b.png"), 1)
	outside := write(t, filepath.Join(base, "elsewhere", "keep.png"), 1)
	wrongDir := write(t, filepath.Join(base, "stuff", "d7.1", "c.png"), 1)
	nested := write(t, filepath.Join(root, "d7.1", "sub", "n.png"), 1)
	link := filepath.Join(root, "d7.1", "link.png")
	if err := os.Symlink(outside, link); err != nil {
		t.Fatal(err)
	}
	RemoveStored("d7.1", []string{mine, other, outside, wrongDir, nested, link, filepath.Join(root, "d7.1", "..", "n1", "b.png"), "rel.png"})
	for _, p := range []string{other, outside, wrongDir, nested, sib} {
		if _, err := os.Lstat(p); err != nil {
			t.Errorf("%s removed", p)
		}
	}
	if _, err := os.Lstat(link); err != nil {
		t.Error("a symlink row must not be followed or removed")
	}
	if _, err := os.Stat(mine); !os.IsNotExist(err) {
		t.Error("own file stays")
	}
	real := write(t, filepath.Join(base, "real", "r.png"), 1)
	if err := os.MkdirAll(root, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Dir(real), filepath.Join(root, "n8")); err != nil {
		t.Fatal(err)
	}
	RemoveStored("n8", []string{filepath.Join(root, "n8", "r.png")})
	if _, err := os.Stat(real); err != nil {
		t.Error("a symlinked owner folder was followed")
	}
	for _, bad := range []string{"", "..", "draft", "n", "d1"} {
		RemoveStored(bad, []string{filepath.Join(root, "draft", "x")})
	}
	last := write(t, filepath.Join(root, "n5", "z.png"), 1)
	RemoveStored("n5", []string{last})
	if _, err := os.Stat(filepath.Dir(last)); !os.IsNotExist(err) {
		t.Error("an emptied owner folder stays")
	}
}

func TestDraftsAndPrune(t *testing.T) {
	root := t.TempDir()
	now := time.Date(2026, 12, 22, 20, 45, 12, 0, time.Local)
	d1, err := NewDraft(root, now)
	if err != nil || filepath.Base(d1) != "20261222-204512-1" {
		t.Fatalf("%s %v", d1, err)
	}
	d2, _ := NewDraft(root, now)
	if filepath.Base(d2) != "20261222-204512-2" {
		t.Fatal(d2)
	}
	if info, _ := os.Stat(d1); info.Mode().Perm() != 0o700 {
		t.Fatal(info.Mode())
	}
	old := filepath.Join(root, "draft", "20261207-204511-1")
	edge := filepath.Join(root, "draft", "20261208-204512-1")
	recent := filepath.Join(root, "draft", "20261215-100000-3")
	for _, p := range []string{old, edge, recent, filepath.Join(root, "draft", "20260101-000000-1.keep"),
		filepath.Join(root, "draft", "notes"), filepath.Join(root, "d1399.1"), filepath.Join(root, "n12")} {
		write(t, filepath.Join(p, "f.png"), 1)
	}
	outside := write(t, filepath.Join(t.TempDir(), "keep", "f.png"), 1)
	if err := os.Symlink(filepath.Dir(outside), filepath.Join(root, "draft", "20200101-000000-1")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Dir(outside), filepath.Join(old, "link")); err != nil {
		t.Fatal(err)
	}
	n, err := PruneDrafts(root, now)
	if err != nil || n != 1 {
		t.Fatalf("%d %v", n, err)
	}
	if _, err := os.Stat(old); !os.IsNotExist(err) {
		t.Fatal("old draft kept")
	}
	for _, p := range []string{edge, recent, d1, filepath.Join(root, "draft", "20260101-000000-1.keep"),
		filepath.Join(root, "draft", "notes"), filepath.Join(root, "d1399.1"), filepath.Join(root, "n12"),
		filepath.Join(root, "draft", "20200101-000000-1"), outside} {
		if _, err := os.Lstat(p); err != nil {
			t.Errorf("%s removed", p)
		}
	}
	if n, err := PruneDrafts(t.TempDir(), now); n != 0 || err != nil {
		t.Fatal(n, err)
	}
}

func TestSecondPasteIntoADraftCountsWhatItHolds(t *testing.T) {
	d := t.TempDir()
	draft, err := NewDraft(filepath.Join(d, "attach"), time.Now())
	if err != nil {
		t.Fatal(err)
	}
	var first []string
	for i := 0; i < MaxCount-1; i++ {
		first = append(first, write(t, filepath.Join(d, "s", string(rune('a'+i))+".bin"), 1))
	}
	fs, err := Resolve(first, nil, Usage{})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := Copy(draft, fs); err != nil {
		t.Fatal(err)
	}
	have, err := Used(draft)
	if err != nil || have.Count != MaxCount-1 || have.Bytes != MaxCount-1 {
		t.Fatalf("%+v %v", have, err)
	}
	two := []string{write(t, filepath.Join(d, "t", "x.bin"), 1), write(t, filepath.Join(d, "t", "y.bin"), 1)}
	if _, err := Resolve(two, nil, have); reason(t, err) != TooMany {
		t.Fatalf("12th ok, 13th refused: %v", err)
	}
	if _, err := Resolve(two[:1], nil, have); err != nil {
		t.Fatal(err)
	}
	if u, err := Used(filepath.Join(d, "none")); err != nil || u != (Usage{}) {
		t.Fatalf("%+v %v", u, err)
	}
}

func TestSymlinkTypeIsCheckedOnTheTarget(t *testing.T) {
	d := t.TempDir()
	secret := write(t, filepath.Join(d, "id_rsa"), 3)
	link := filepath.Join(d, "x.png")
	if err := os.Symlink(secret, link); err != nil {
		t.Fatal(err)
	}
	if _, err := Resolve([]string{link}, ItemTypes, Usage{}); reason(t, err) != BadType {
		t.Fatalf("a png link to a non-image: %v", err)
	}
	if _, err := Resolve([]string{link}, nil, Usage{}); err != nil {
		t.Fatalf("a paste takes any file: %v", err)
	}
	if err := os.MkdirAll(filepath.Join(d, "dir"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(secret, filepath.Join(d, "dir", "y.png")); err != nil {
		t.Fatal(err)
	}
	write(t, filepath.Join(d, "dir", "ok.png"), 1)
	if _, err := Resolve([]string{filepath.Join(d, "dir")}, ItemTypes, Usage{}); reason(t, err) != BadType {
		t.Fatalf("a png link to a non-image inside a folder: %v", err)
	}
}
