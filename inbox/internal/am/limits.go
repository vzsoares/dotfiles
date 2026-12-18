package am

import "encoding/json"

const (
	// LegacyMaxMessage is agent-manager's message cap before `limits` existed.
	LegacyMaxMessage = 8000
	// ArgvMax keeps a message under Linux's 128 KiB cap on one argv string:
	// Send passes it as an argument.
	ArgvMax = 124 * 1024
)

// MaxMessageBytes is the largest message agent-manager takes, from
// `agent-manager limits --json`; LegacyMaxMessage on any error.
func MaxMessageBytes() int {
	r, err := run([]string{"agent-manager", "limits", "--json"})
	if err != nil || r.code != 0 {
		return LegacyMaxMessage
	}
	return limitFrom(r.stdout)
}

func limitFrom(out string) int {
	var v struct {
		MaxMessageBytes int `json:"max_message_bytes"`
	}
	if json.Unmarshal([]byte(out), &v) != nil || v.MaxMessageBytes <= 0 {
		return LegacyMaxMessage
	}
	return min(v.MaxMessageBytes, ArgvMax)
}
