package inbox

// AttachmentCounts is how many attachments each owner (d<ask id>, n<note id>)
// holds, read in one query.
func (ib *Inbox) AttachmentCounts() (map[string]int, error) {
	ib.mu.Lock()
	defer ib.mu.Unlock()
	rows, err := ib.conn.QueryContext(ctx, "SELECT owner, COUNT(*) FROM attachments GROUP BY owner")
	if err != nil {
		return nil, dbErr(err)
	}
	defer rows.Close()
	out := map[string]int{}
	for rows.Next() {
		var owner string
		var n int
		if err := rows.Scan(&owner, &n); err != nil {
			return nil, dbErr(err)
		}
		out[owner] = n
	}
	return out, dbErr(rows.Err())
}
