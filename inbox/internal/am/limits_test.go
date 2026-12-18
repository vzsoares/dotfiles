package am

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestMaxMessageBytesReadsAgentManager(t *testing.T) {
	data := fakes(t, live)
	if got := MaxMessageBytes(); got != LegacyMaxMessage {
		t.Fatalf("no limits command: %d", got)
	}
	cases := map[string]int{
		`{"max_message_bytes": 65536, "max_sender_name_bytes": 64}`: 65536,
		`{"max_message_bytes": 1048576}`:                            ArgvMax,
		`{"max_message_bytes": 0}`:                                  LegacyMaxMessage,
		`not json`:                                                  LegacyMaxMessage,
	}
	for out, want := range cases {
		if err := os.WriteFile(filepath.Join(data, "limits.json"), []byte(out), 0o644); err != nil {
			t.Fatal(err)
		}
		if got := MaxMessageBytes(); got != want {
			t.Errorf("%s: got %d, want %d", out, got, want)
		}
	}
}

func TestChiefSendsA20KBMessageWhole(t *testing.T) {
	data := withZenChief(t, chiefs)
	msg := strings.Repeat("ção ✓ build step ok\n", 20*1024/len("ção ✓ build step ok\n")) + "END"
	if id, errText, _ := (Exec{}).Chief(msg); id == "" || errText != "" {
		t.Fatalf("id %q err %q", id, errText)
	}
	got := sends(t, data)
	if len(got) != 1 || !slices.Contains(got[0], msg) {
		t.Fatalf("message not passed whole: %d sends", len(got))
	}
}
