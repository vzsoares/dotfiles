# The user's part of a task page (Human Only)

Use this for every step only the user can do, on the board page and in the
cockpit ask. The reader has not followed the task and reads on a narrow panel.
The goal is conversion: the share of steps they read, want and finish.

## Is it theirs?

- **Theirs:** a phone, a printer, their eyes or ears; a login, a code, a mailbox;
  a secret; money; a message to a person; accepting terms; a choice.
- **Not theirs:** anything an agent can run after a yes. That is an approval
  (`--agent-runs` or `--prod`), never commands for them to paste.
- **On the day you write it, check:** is it still true? Did they answer it before
  (`zen-inbox list --all`)? Did you run the command, or see the click path? If
  you could not, the step says so.
- **A step that is only on a page waits for weeks.** Every step under "Now" also
  goes to the cockpit, with the same words and the same minutes.

## The section

At the top of the page, right after one line on the task:

```text
<One line: what this task is and where it stands.>

## Your part (Human Only)
**<n> steps now · <n> min · then <what they get>.**
<n> waiting · <n> blocked · <n> parked

### Now
- [ ] <step>
### Waiting (nothing to do)
- [ ] <step> · waits for <name or event>, about <day>
### Blocked
- [ ] <step> · blocked <day>: "<their words>"
### Parked by you
- [ ] <step> · "<their words>", <day>
```

Nothing to do today:

```text
## Your part (Human Only)
**Nothing for you now.** Next: <step> (<n> min), when <event>,
about <day>.
```

No step left at all: `**Nothing left for you.** <What agents still finish.>`

- Leave out empty groups and zero counts.
- Below it: `## What agents did and still do`, then `## History and notes`. The
  old agent wording moves there word for word, as plain text and never under a
  step: a second to-do for the same step would be counted twice.
- Many old lines? First ask one question that can move or drop them together. That
  beats rewriting them one by one.
- Each step is its own top-level to-do with its own first words and no number:
  the board tool counts only those and ticks by how they start. No toggles.

## One step

```text
- [ ] <Verb + thing> · <n> min · <phone, Mac, paper, browser>
  - **Why:** <what they get, and what it frees>
  - **Open:** <full address> > **Menu** > **Button**
  - **Need:** <which account, phone, card>
  - **Ready:** <what an agent prepared; the text to paste>
  - **Done =** <what they see when it worked>
  - **State:** <in the cockpit: 123.4, or: not asked yet>
```

- First line: 60 characters at most. It must make sense alone.
- Leave out Need and Ready when empty. Never leave out Why, Done and State.
- Steps under Waiting, Blocked and Parked keep one line, plus two at most.

## The ask

**To do something** (login, secret, payment, message, setting):

```text
zen-inbox ask <task> --manual --title "<Name>: <n> steps, <n> min" \
  -q "<the step's first line> (<n> min)" --body -
```

```text
**<Why, in one line.>**

1. Open <full address>
2. <one click or one paste per line>

**Done =** <what they see>.
Can't or won't? Press `f` and type `blocked by ...` or
`wont do`. Both are fine answers.
```

**To check something** (look, listen, try):

```text
zen-inbox ask <task> --title "<Name>: <n> looks, <n> min" \
  -q "Check <thing> on your phone: all right? (<n> min)" \
  -o "Works: close it" \
  -o "Skip it: close it as not checked" \
  -o "Later: ask me again another day" --body -
```

```text
**<Why, in one line.>**

1. Open <full address>
2. Look: <yes/no thing> · <yes/no thing> · <yes/no thing>

Something wrong? Press `f` and type what you see.
```

A check offers those three choices, never two. It starts with `Check`, on the
page and in the question: the weekly count finds it by that word. No `--rec` on
a check: the panel selects the first choice, `Works`, without marking it
recommended. A check that needs a command to paste is a `--manual` ask: only
that form takes a block they can copy.

**To decide:** `-q "<Question>? (1 min)"`, two to four `-o "<Choice>: <what
happens then>"`. The body says why now, and what happens with no answer. Use
`--rec` only when you can say why.

- The list shows the **title**, not the question, and may cut it after 20
  letters. All asks of one task share it, so it names the sitting:
  `Shop: 3 looks, 8 min`.
- Send the quick choices first. An open manual step holds back their other
  answers to you in that task.
- No rollback block. If a way back matters, it is one line.

## The kinds

**1. Phone or device check** · ask: check

```text
- [ ] Check the invite on your phone · 3 min · phone
  - **Why:** guests see this page first; ends the phone test
  - **Open:** https://example.com/e/sample
  - **Look:** no text is cut · the photo loads · the button works
  - **Ready:** pictures in note n12; they can't show scrolling
  - **Done =** three times yes
  - **State:** in the cockpit: 123.4
```

Three things to look at, at most. If a picture can answer it, send the picture.

**2. A look at production** · ask: check, with before and after pictures

```text
- [ ] Check the new home page · 1 min · any browser
  - **Why:** live since Tue 22 Dec, 19:22; cheap to change now
  - **Open:** https://example.com
  - **Look:** does the first sentence sound like you?
  - **Ready:** an agent checked links, sizes and errors
  - **Done =** yes, or one line on what to change
  - **State:** in the cockpit: 123.4
```

An agent looks first. Ask only for taste, or for what only they know.

**3. Login, 2FA or mailbox** · ask: do

```text
- [ ] Sign in to the hosting panel · 1 min · Mac + phone
  - **Why:** an agent then does the other 4 steps alone
  - **Open:** https://panel.example.com, in Chrome
  - **Need:** the company account; the code app on your phone
  - **Done =** you see the list of sites
  - **State:** in the cockpit: 123.4; an agent waits until 22:30
```

Ask while an agent is waiting, and say how long the login lasts. Never ask for
the code itself. Mailbox: give the sender, subject and hour to search for, then
the one link to click.

**4. Secret or token** · ask: do

```text
- [ ] Create the mail token and save it · 5 min · Mac
  - **Why:** the site can send its e-mails again
  - **Open:** https://mail.example.com/tokens > **Create token**
  - **Ready:** name `site-prod`, right **Send only**, 1 year
  - **Save:** run the block in the cockpit; paste when it asks
  - **Done =** the terminal says `40 characters saved`
  - **State:** in the cockpit: 123.4
```

The ask's body adds this block:

```zsh
read -s "T?Paste the token, then press enter: "; echo
printf "export MAIL_TOKEN='%s'\n" "$T" \
  >> ~/.zshrc.local
echo "${#T} characters saved"; unset T
```

The value never goes in chat, an answer, the page or a picture. Say how long it
should be, so an empty paste shows. An agent then checks it without printing it.

**5. Payment or purchase** · ask: do. Not agreed yet? Ask it first as a decision

```text
- [ ] Add R$ 50 of picture credit · 3 min · card
  - **Why:** customers can make pictures again
  - **Open:** https://pics.example.com/billing > **Add credit**
  - **Cost:** R$ 50 once, no renewal, lasts about 2 months
  - **Need:** your card; the company account
  - **Done =** the page shows a balance of R$ 50
  - **If not:** pictures stay off; the rest works
  - **State:** in the cockpit: 123.4
```

The amount is in the question too. Monthly: the renewal day and how to cancel.

**6. Message to a person** · ask: do

```text
- [ ] Send Ana the contract question · 2 min · WhatsApp
  - **Why:** the answer lets the contract page go live
  - **Open:** your chat with Ana
  - **Ready:** the text below, in Portuguese
  - **Done =** sent; it then moves to Waiting
  - **State:** in the cockpit: 123.4
```

```text
Oi Ana! Uma dúvida rápida sobre o contrato: o prazo de
30 dias conta da assinatura ou do primeiro pagamento?
Se puder responder até sexta, já publico a página.
```

The text is in the reader's language and the user's voice, five lines at most,
no internal names. If they did not ask for this contact, make it a decision
first: "Write to Ana? Yes / No, drop it".

**7. Deletion, or any step with no way back** · ask: an approval when an agent
can run it, else do

```text
- [ ] Delete the old picture store · 2 min · any browser
  - **Why:** tidies up; saves R$ 0,10 a month; no rush
  - **You lose:** 240 old pictures, last opened in March
  - **You keep:** a copy on this Mac, opened Tue 22 Dec: 240 files
  - **No way back** once you confirm
  - **Open:** https://cloud.example.com > **old-pics** > **Delete**
  - **Careful:** not **new-pics**, just below it
  - **Done =** old-pics is gone from the list
  - **State:** in the cockpit: 123.4
```

The copy comes first, and somebody opened it. No copy? The question says so. One
deletion per ask.

**8. Decision** · ask: decide

```text
- [ ] Decide: show prices on the home page? · 1 min
  - **Why now:** the page is rebuilt on Mon 28 Dec
  - **a:** show them; fewer questions by chat
  - **b:** hide them; people must write to you first
  - **No answer:** they stay hidden, as today
  - **State:** in the cockpit: 123.4
```

One question at a time, with one way to answer it.

**9. Waiting for a person** · no ask until the reminder day

```text
- [ ] The contract answer · waits for Ana since Tue 22 Dec
  - **Then you:** paste it to chief (2 min)
  - **Remind:** Mon 28 Dec, with the text ready that day
```

**10. Blocked** · no ask

```text
- [ ] Move the code e-mail · blocked Wed 23 Dec: "no access yet"
  - **Holds up:** the nightly sign-in, off since that day
  - **Asked again only if:** the access arrives
```

Their words, not yours. No reason given? Write "no reason given" and ask once, in
the next sitting they start: someone else must do it · I need access · not now ·
drop it.

**11. A setting in a dashboard** · ask: do

```text
- [ ] Switch on order alerts · 2 min · any browser
  - **Why:** you hear of a sale in seconds, not the next day
  - **Open:** https://shop.example.com/settings/alerts
  - **Change:** **New order** from `off` to `on`, then **Save**
  - **Done =** it still says `on` after a reload
  - **State:** in the cockpit: 123.4
```

Link the exact page, not the home page. Not seen it yourself? Say: "I have not
seen this page; the names may differ."

**12. Run or restart something on this Mac** · ask: do. Most are an agent's

```text
- [ ] Restart the panel · 1 min · Mac
  - **Why:** pasting pictures starts working
  - **Stops:** the panel, for 10 seconds; nothing is lost
  - **Run:** the one line in the cockpit; an agent ran it today
  - **Done =** it prints `panel running`
  - **State:** in the cockpit: 123.4
```

## Order under "Now"

1. What runs out first: a date, or an agent waiting right now.
2. Then the shortest step with a gain they can see.
3. Steps that share a phone, a login or a place stay together.
4. Money, messages and deletions last, one at a time.
5. Stop at about 15 minutes; put the rest under `### After that`. A step of 30
   minutes or more stands alone.

## Words and numbers

| Not this | This |
| --- | --- |
| passed on prod in `v1.23.4` | live since Tue 22 Dec, 19:22 |
| DLQ, webhook, trigger, RLS | what it does: "the list of failed sign-ins" |
| unblocks the P3 line | customers can use their own address |
| quick, simple, just | the minutes |
| ASAP, today, 12-23 | by Thu 31 Dec |

- Minutes are 1, 2, 5, 10, 15, 30 or 60, hands on, not padded. Waiting time goes
  apart: "2 min, then 1 h alone".
- A field is two panel rows at most (160 characters). A fenced line is 70.
- Buttons are bold, in the language the screen uses. An id goes only in State.
- **Never on the page or in an ask:** a secret or any part of it, a code, a
  client's name, CPF, phone, e-mail or chat id. In a public repo also no project
  names and no private ids.

## After the answer

| They say | You do |
| --- | --- |
| Done | look at the log or page first; tick when it took effect. If not, say what you saw and send a shorter way |
| Works | tick it |
| Skip it | tick it; start the line with `Not checked <day>:` |
| what is wrong | tick the check, give the fault to an agent |
| Later (a check or a step) | leave it under Now; ask again in a later sitting or on another day, never the same day. Second Later: ask "keep or drop?" |
| wont do | drop it with the day, in their words; never ask again |
| blocked | move it to Blocked, in their words |
| you do it | do it or file the approval |
| a question back | the text failed: answer, then rewrite the step |

## The weekly count

Runs in under a second and only reads. Chief runs it on Monday.

```zsh
zen-inbox list --all --json | jq -r '
def ts: sub("\\.[0-9]+";"") | sub("\\+00:00$";"Z") | fromdate;
def out: ((.answer_text // "") | ascii_downcase
    | gsub("\\[attached:[^]]*\\]\\s*";"") | sub("^\\s+";"")) as $t
  | if .status == "open" then "open"
    elif .answer_option == "a" then "done"
    elif .answer_option == "c" then "later"
    elif .answer_option == "b" then
      (if .kind == "manual" then "later" else "skip" end)
    elif ($t|test("^(a\\b|done|works|ok\\b|fine|yes)")) then "done"
    elif ($t|test("wont do|^no\\b|^none")) then "wont"
    elif ($t|test("block|wait")) then "blocked"
    else "words" end;
[.[] | select(.status != "withdrawn" and .status != "blocked")
  | select(.kind == "manual" or (.question|startswith("Check ")))
  | {w: (.created_at|ts|strftime("%G-W%V")), o: out,
     m: (if (.answered_at // "") != "" then ((.answered_at|ts)-(.created_at|ts))/60
         else null end)}]
| group_by(.w)[]
| ([.[].m | numbers] | sort) as $m
| [.[0].w, length] + [("done","skip","later","wont","blocked",
    "words","open") as $k | map(select(.o==$k)) | length]
  + [($m[(($m|length)/2)|floor] // 0 | floor)]
| @tsv'
```

It prints one line a week: week, asked, done, skip, later, won't, blocked, words,
still open, middle minutes.

- **Done / Asked** is the conversion. A fair first goal is 85%.
- **Words** is the one to push down. It means you had to explain something: the
  step broke, or was not clear.
- **Won't** and **Blocked** are honest answers, not failures. If they rise, we ask
  for things you do not want.
- **Middle time** stands in for "read": the panel does not record when you open an
  ask.
- Compare weeks with each other. The command counts a little low, because it
  cannot read every free answer.

The line for the Monday report:
`Your steps: <n> asked, <n> done (<n>%), <n> won't do, <n> blocked, <n> later, <n> in words.`

## Short form

For a prompt that cannot load the skill:

```text
My steps go at the top of the page, after one line on the task:
  ## Your part (Human Only)
  **<n> steps now · <n> min · then <what I get>.**
  - [ ] <Verb + thing> · <n> min · <device>
    Why: my gain. Open: full address > clicks. Need. Ready.
    Done = what I see. State: ask id, or not asked yet.
Then Waiting, Blocked and Parked, one line each, in my words. No
step: "Nothing for you now. Next: <step>, when <event>".
Mine only if an agent cannot do it even after my yes, it is still
true, and I have not answered it before. A check is a choice
(Works / Skip it / Later), a step is --manual, both with the page's
words.
Never a secret, a code or client data.
```
