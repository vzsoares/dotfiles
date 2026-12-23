package tui

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"
)

// clipTimeout bounds one clipboard read.
var clipTimeout = 5 * time.Second

var errClipTimeout = errors.New("clipboard read timed out")

const clipMax = 16 << 20

// clipData is what the clipboard held: a PNG written under the read's
// temp dir, file paths, or text. All empty means nothing usable.
type clipData struct {
	image string
	files []string
	text  string
}

// clipReader reads the clipboard, writing any image under dir, and returns
// when ctx ends.
type clipReader func(ctx context.Context, dir string) (clipData, error)

func readClipboard(ctx context.Context, dir string) (clipData, error) {
	if runtime.GOOS == "darwin" {
		return readMac(ctx, dir)
	}
	return readLinux(ctx, dir)
}

// pasteboardJS reads the general pasteboard in the order image, files, text
// and prints one JSON object. argv[0] is the PNG path; argv[1], when given,
// names another pasteboard.
const pasteboardJS = `ObjC.import('AppKit');
function run(argv) {
  var pb = argv[1] ? $.NSPasteboard.pasteboardWithName(argv[1]) : $.NSPasteboard.generalPasteboard;
  var png = pb.dataForType($.NSPasteboardTypePNG);
  if (png && png.length > 0) {
    png.writeToFileAtomically($(argv[0]), true);
    return JSON.stringify({image: true});
  }
  var opts = $({NSPasteboardURLReadingFileURLsOnlyKey: true});
  var urls = pb.readObjectsForClassesOptions($([$.NSURL]), opts);
  var files = [];
  if (urls) {
    for (var i = 0; i < urls.count; i++) { files.push(ObjC.unwrap(urls.objectAtIndex(i).path)); }
  }
  if (files.length > 0) { return JSON.stringify({files: files}); }
  var s = pb.stringForType($.NSPasteboardTypeString);
  return JSON.stringify({text: s ? ObjC.unwrap(s) : ''});
}`

func readMac(ctx context.Context, dir string) (clipData, error) {
	png := filepath.Join(dir, "clip.png")
	if p, err := exec.LookPath("pngpaste"); err == nil {
		if _, err := runClip(ctx, p, png); err == nil {
			if st, err := os.Stat(png); err == nil && st.Size() > 0 {
				return clipData{image: png}, nil
			}
		}
		if ctx.Err() != nil {
			return clipData{}, ctx.Err()
		}
	}
	out, err := runClip(ctx, "osascript", "-l", "JavaScript", "-e", pasteboardJS, png)
	if err != nil {
		return clipData{}, err
	}
	var r struct {
		Image bool     `json:"image"`
		Files []string `json:"files"`
		Text  string   `json:"text"`
	}
	if err := json.Unmarshal(bytes.TrimSpace(out), &r); err != nil {
		return clipData{}, fmt.Errorf("unreadable answer from osascript: %w", err)
	}
	if r.Image {
		return clipData{image: png}, nil
	}
	return clipData{files: r.Files, text: r.Text}, nil
}

// clipTool is a Linux clipboard program: how it lists and reads a type.
type clipTool struct {
	list func() []string
	get  func(typ string) []string
}

func linuxTool() (string, clipTool, bool) {
	if p, err := exec.LookPath("wl-paste"); err == nil && os.Getenv("WAYLAND_DISPLAY") != "" {
		return p, clipTool{
			list: func() []string { return []string{"--list-types"} },
			get:  func(t string) []string { return []string{"--no-newline", "--type", t} },
		}, true
	}
	if p, err := exec.LookPath("xclip"); err == nil {
		return p, clipTool{
			list: func() []string { return []string{"-selection", "clipboard", "-t", "TARGETS", "-o"} },
			get:  func(t string) []string { return []string{"-selection", "clipboard", "-t", t, "-o"} },
		}, true
	}
	return "", clipTool{}, false
}

func readLinux(ctx context.Context, dir string) (clipData, error) {
	bin, tool, ok := linuxTool()
	if !ok {
		return clipData{}, errors.New("no clipboard tool: install wl-clipboard or xclip")
	}
	out, err := runClip(ctx, bin, tool.list()...)
	if err != nil {
		return clipData{}, nil
	}
	have := map[string]bool{}
	for _, t := range strings.Fields(string(out)) {
		have[t] = true
	}
	if have["image/png"] {
		data, err := runClip(ctx, bin, tool.get("image/png")...)
		if err != nil {
			return clipData{}, err
		}
		png := filepath.Join(dir, "clip.png")
		if len(data) > 0 {
			if err := os.WriteFile(png, data, 0o600); err != nil {
				return clipData{}, err
			}
			return clipData{image: png}, nil
		}
	}
	for _, t := range []string{"text/uri-list", "x-special/gnome-copied-files"} {
		if !have[t] {
			continue
		}
		data, err := runClip(ctx, bin, tool.get(t)...)
		if err != nil {
			return clipData{}, err
		}
		var files []string
		for _, ln := range strings.Split(string(data), "\n") {
			if p, ok := fileURLPath(strings.TrimSpace(ln)); ok {
				files = append(files, p)
			}
		}
		if len(files) > 0 {
			return clipData{files: files}, nil
		}
	}
	for _, t := range []string{"text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING"} {
		if have[t] {
			data, err := runClip(ctx, bin, tool.get(t)...)
			return clipData{text: string(data)}, err
		}
	}
	return clipData{}, nil
}

// capBuf keeps what a program wrote up to clipMax.
type capBuf struct {
	b    bytes.Buffer
	over bool
}

func (c *capBuf) Write(p []byte) (int, error) {
	if room := clipMax - c.b.Len(); len(p) > room {
		c.over = true
		p = p[:room]
	}
	c.b.Write(p)
	return len(p), nil
}

// runClip runs a program with ctx, in its own process group so that its end
// takes any child with it.
func runClip(ctx context.Context, name string, args ...string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, name, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Cancel = func() error { return syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL) }
	cmd.WaitDelay = time.Second
	var out, errs capBuf
	cmd.Stdout, cmd.Stderr = &out, &errs
	err := cmd.Run()
	if ctx.Err() != nil {
		return nil, ctx.Err()
	}
	if err != nil {
		var ee *exec.ExitError
		if errors.As(err, &ee) {
			why, _, _ := strings.Cut(strings.TrimSpace(errs.b.String()), "\n")
			return nil, fmt.Errorf("%s exited %d: %s", filepath.Base(name), ee.ExitCode(), why)
		}
		return nil, err
	}
	if out.over {
		return nil, fmt.Errorf("clipboard is over %d MiB", clipMax>>20)
	}
	return out.b.Bytes(), nil
}
