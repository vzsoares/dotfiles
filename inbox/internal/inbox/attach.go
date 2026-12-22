package inbox

import (
	"errors"
	"os"
	"path/filepath"
	"strconv"

	"github.com/vzsoares/dotfiles/inbox/internal/attach"
	"github.com/vzsoares/dotfiles/inbox/internal/pyfmt"
)

// schemaV19 adds the attachments of a note or an ask. Additive: a v18 binary
// never reads the table, so it keeps working and its delete/purge and note
// pruning leave the rows and copies behind (they show as missing at worst).
const schemaV19 = `
CREATE TABLE attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX attachments_owner ON attachments (owner, id);
`

// Attachment is one picture of an item. Owner is d<ask id> or n<note id>.
type Attachment struct {
	ID                int64
	Owner, Kind, Name string
	Path, CreatedAt   string
	Bytes             int64
}

// Missing is a stored path that is no longer a regular file.
func (a Attachment) Missing() bool {
	st, err := os.Stat(a.Path)
	return err != nil || !st.Mode().IsRegular()
}

func (a Attachment) JSON() pyfmt.Object {
	return pyfmt.Object{{Key: "id", Value: a.ID}, {Key: "kind", Value: a.Kind}, {Key: "name", Value: a.Name},
		{Key: "path", Value: a.Path}, {Key: "bytes", Value: a.Bytes}, {Key: "missing", Value: a.Missing()}}
}

// DecisionOwner and NoteOwner are the owner keys, also the folder names.
func DecisionOwner(id string) string { return "d" + id }
func NoteOwner(id int64) string      { return "n" + strconv.FormatInt(id, 10) }

func (ib *Inbox) attachRoot() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return "", errf(4, "no home directory: %s", err)
	}
	return attach.Root(home), nil
}

// attachErr words a refusal for the CLI: exit 2, naming the file.
func attachErr(err error) error {
	var ae *attach.Error
	if errors.As(err, &ae) {
		return errf(2, "%s", ae.Error())
	}
	return errf(4, "attach: %s", err)
}

// checkAttach refuses a bad source or cap before anything is written.
func checkAttach(paths []string, have attach.Usage) ([]attach.File, error) {
	if len(paths) == 0 {
		return nil, nil
	}
	files, err := attach.Resolve(paths, attach.ItemTypes, have)
	if err != nil {
		return nil, attachErr(err)
	}
	return files, nil
}

func (ib *Inbox) attachUsage(owner string) (attach.Usage, error) {
	var u attach.Usage
	err := ib.conn.QueryRowContext(ctx,
		"SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM attachments WHERE owner = ?", owner).Scan(&u.Count, &u.Bytes)
	return u, err
}

// storeAttachments copies files into the owner's folder and records them,
// inside the caller's transaction. A failure removes the copies it made.
func (ib *Inbox) storeAttachments(owner string, files []attach.File) ([]Attachment, error) {
	if len(files) == 0 {
		return nil, nil
	}
	root, err := ib.attachRoot()
	if err != nil {
		return nil, err
	}
	dir, err := attach.OwnerDir(root, owner)
	if err != nil {
		return nil, attachErr(err)
	}
	stored, err := attach.Copy(dir, files)
	if err != nil {
		return nil, attachErr(err)
	}
	at := stamp()
	out := make([]Attachment, 0, len(stored))
	for _, s := range stored {
		res, err := ib.conn.ExecContext(ctx, "INSERT INTO attachments (owner, kind, name, path, bytes, created_at)"+
			" VALUES (?, ?, ?, ?, ?, ?)", owner, s.Kind, s.Name, s.Path, s.Bytes, at)
		var id int64
		if err == nil {
			id, err = res.LastInsertId()
		}
		if err != nil {
			for _, w := range stored {
				_ = os.Remove(w.Path)
			}
			return nil, err
		}
		out = append(out, Attachment{ID: id, Owner: owner, Kind: s.Kind, Name: s.Name, Path: s.Path, Bytes: s.Bytes, CreatedAt: at})
	}
	return out, nil
}

// removeCopies deletes the files a call copied when its transaction failed,
// by their stored paths; the owner folder is never removed wholesale.
func removeCopies(added []Attachment) {
	for _, a := range added {
		_ = os.Remove(a.Path)
		_ = os.Remove(filepath.Dir(a.Path))
	}
}

// storedPaths are the paths of the owner's rows, read before the rows go.
func (ib *Inbox) storedPaths(where string, args ...any) (map[string][]string, error) {
	rows, err := ib.conn.QueryContext(ctx, "SELECT owner, path FROM attachments WHERE "+where+" ORDER BY id", args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := map[string][]string{}
	for rows.Next() {
		var owner, path string
		if err := rows.Scan(&owner, &path); err != nil {
			return nil, err
		}
		out[owner] = append(out[owner], path)
	}
	return out, rows.Err()
}

// dropStored removes the copies of rows that are gone.
func dropStored(stored map[string][]string) {
	for owner, paths := range stored {
		attach.RemoveStored(owner, paths)
	}
}

// ownerOf maps an ask id, nN or a bare note number to an owner key; it must exist.
func (ib *Inbox) ownerOf(id string) (string, error) {
	if digits(id) {
		id = "n" + id
	}
	kind, key, err := ParseTarget(id)
	if err != nil {
		return "", err
	}
	switch kind {
	case KindDecision:
		ds, err := ib.selAny("id = ?", key)
		if err != nil {
			return "", dbErr(err)
		}
		if len(ds) == 0 {
			return "", errf(2, "no decision %s", key)
		}
		return DecisionOwner(key), nil
	case KindNote:
		n, _ := strconv.ParseInt(key[1:], 10, 64)
		ns, err := ib.selNotesAny("id = ?", n)
		if err != nil {
			return "", dbErr(err)
		}
		if len(ns) == 0 {
			return "", errf(2, "no note %s", key)
		}
		return NoteOwner(n), nil
	}
	return "", errf(2, "%s takes no attachments: use an ask or note id", id)
}

// Attachments lists an item's attachments in attach order.
func (ib *Inbox) Attachments(id string) ([]Attachment, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	owner, err := ib.ownerOf(id)
	if err != nil {
		return nil, err
	}
	return ib.attachmentsOf(owner)
}

func (ib *Inbox) attachmentsOf(owner string) ([]Attachment, error) {
	rows, err := ib.conn.QueryContext(ctx,
		"SELECT id, owner, kind, name, path, bytes, created_at FROM attachments WHERE owner = ? ORDER BY id", owner)
	if err != nil {
		return nil, dbErr(err)
	}
	defer rows.Close()
	out := []Attachment{}
	for rows.Next() {
		var a Attachment
		if err := rows.Scan(&a.ID, &a.Owner, &a.Kind, &a.Name, &a.Path, &a.Bytes, &a.CreatedAt); err != nil {
			return nil, dbErr(err)
		}
		out = append(out, a)
	}
	return out, dbErr(rows.Err())
}

// Attach adds files to an existing ask or note and returns what it stored.
// The ownership rule is amend's: an open ask of the caller's session, or a
// note the caller sent, unless force.
func (ib *Inbox) Attach(id, caller string, force bool, paths []string) ([]Attachment, error) {
	if len(paths) == 0 {
		return nil, errf(2, "give a file or folder to attach")
	}
	ib.mu.Lock()
	defer ib.mu.Unlock()
	var added []Attachment
	err := ib.immediate(func() error {
		owner, err := ib.ownerOf(id)
		if err != nil {
			return err
		}
		if err := ib.mayAttach(id, owner, caller, force); err != nil {
			return err
		}
		have, err := ib.attachUsage(owner)
		if err != nil {
			return err
		}
		files, err := checkAttach(paths, have)
		if err != nil {
			return err
		}
		if added, err = ib.storeAttachments(owner, files); err != nil || len(added) == 0 || owner[0] != 'd' {
			return err
		}
		return ib.exec("UPDATE decisions SET updated_at = ?, rev = rev + 1 WHERE id = ?", stamp(), owner[1:])
	})
	if err != nil {
		removeCopies(added)
		return nil, err
	}
	return added, nil
}

func (ib *Inbox) mayAttach(id, owner, caller string, force bool) error {
	if owner[0] == 'd' {
		d, err := ib.openOwned(owner[1:], caller, force)
		if err == nil && d.Prod != nil {
			return errf(1, "%s is a prod-action ask; withdraw and re-ask", owner[1:])
		}
		return err
	}
	n, _ := strconv.ParseInt(owner[1:], 10, 64)
	ns, err := ib.selNotes("id = ?", n)
	if err != nil {
		return err
	}
	if len(ns) == 0 {
		return errf(2, "no note %s", owner)
	}
	if !force && caller != ns[0].SessionID {
		return errf(1, "%s was sent by session %s; --force overrides", owner, ns[0].SessionID)
	}
	return nil
}
