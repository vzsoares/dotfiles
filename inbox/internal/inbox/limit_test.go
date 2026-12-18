package inbox

import (
	"os"
	"strings"
	"testing"

	"github.com/vzsoares/dotfiles/inbox/internal/am"
)

// TestMain keeps tests off the real agent-manager's `limits`.
func TestMain(m *testing.M) {
	SendLimit = func() int { return am.LegacyMaxMessage }
	os.Exit(m.Run())
}

func withSendLimit(t *testing.T, n int) {
	t.Helper()
	old := SendLimit
	SendLimit = func() int { return n }
	t.Cleanup(func() { SendLimit = old })
}

func TestChiefChatUpToTheLimitGoesWhole(t *testing.T) {
	ib, fake, _ := open(t)
	withSendLimit(t, 65536)
	text := strings.Repeat("ção ✓ log line\n", 20*1024/len("ção ✓ log line\n")) + "END"
	c, err := ib.SendChat("", text)
	if err != nil || c.Status != "queued" {
		t.Fatalf("%+v %v", c, err)
	}
	if len(fake.chiefs) != 1 || !strings.HasSuffix(fake.chiefs[0], text) {
		t.Fatalf("chief got %d messages", len(fake.chiefs))
	}
}

func TestChiefChatOverTheLimitIsRefusedUnstored(t *testing.T) {
	ib, fake, _ := open(t)
	withSendLimit(t, 1000)
	_, err := ib.SendChat("", strings.Repeat("x", 1000-SendMargin+1))
	if err == nil || !strings.Contains(err.Error(), "over the 800 byte limit") {
		t.Fatalf("err %v", err)
	}
	if len(fake.chiefs) != 0 {
		t.Fatal("sent anyway")
	}
	if c, err := ib.SendChat("", strings.Repeat("x", 1000-SendMargin)); err != nil || c.Status != "queued" {
		t.Fatalf("at the budget: %+v %v", c, err)
	}
}

func TestChiefChatBudgetCountsTheTaskHeader(t *testing.T) {
	ib, fake, _ := open(t)
	withSendLimit(t, 1000)
	title := strings.Repeat("t", 100)
	if _, err := ib.SetBrief("s1", "7", &title, nil); err != nil {
		t.Fatal(err)
	}
	budget := 1000 - SendMargin - len("[#7 "+title+"] ")
	if _, err := ib.SendChat("7", strings.Repeat("x", budget+1)); err == nil {
		t.Fatal("over the budget once the header is added, sent anyway")
	}
	if len(fake.chiefs) != 0 {
		t.Fatal("sent anyway")
	}
	if c, err := ib.SendChat("7", strings.Repeat("x", budget)); err != nil || c.Status != "queued" {
		t.Fatalf("at the budget: %+v %v", c, err)
	}
	if len(fake.chiefs[0]) > 1000-SendMargin {
		t.Fatalf("sent %d bytes", len(fake.chiefs[0]))
	}
}
