# The would-be ask

Use this when chief offers a group of finds from the would-be list
(`~/.cache/zen/chief/proposed-tasks.md`) as **one** new board task. The reader
never saw the code and does not remember the find. They read on a narrow panel
and decide in a minute: which lines are worth agent work?

## Bug or new?

Every line is one or the other, and the two never share a section.

- **Bug: works wrong today.** A screen offers it and it fails. Or it says
  something false, loses something, or speaks the wrong language.
- **New: does not exist yet.** All works as built, and we want more. A new rule
  or limit is new too.

Close calls:

- A lock somebody can pass is a bug. A lock nobody built is new.
- Left out on purpose earlier? New, even if it feels broken.
- Half and half? Split it into two lines.
- Cannot tell? New, so nobody builds it without a choice.
- Nobody would ever see a difference? Leave it out of the ask.

## Before writing

An explorer checks the group, writes the ask in the form below, and hands chief
the text with one line per find:

```text
<list line> · bug or new · <screen or place> · <who is hit>
now: <what they see>    right: <what they should see>
sure: seen <day> | likely | not checked    size: small | medium | large
```

- **Already answered?** Search `zen-inbox list --all`. A dropped line does not
  come back without a new fact.
- **Now or Right missing?** The find is not ready. Send the explorer back, or
  leave it out. Never guess what right looks like.

| How sure | Means |
| --- | --- |
| **seen** | an agent saw it in the code or on the screen on the day named on top |
| **likely** | reported earlier, no fix found since, not looked at again |
| **not checked** | somebody said so; nobody confirmed it |

| Size | Agent work |
| --- | --- |
| **small** | under an hour |
| **medium** | a few hours |
| **large** | a day or more, in phases |

## The ask

```text
zen-inbox ask <task> --title "<the task's title>" \
  -q "<Place>: fix these <n> bugs, and build <n> new things too?" \
  -o "The <n> bugs: start them; the new things leave the list" \
  -o "All <n> lines: start the bugs and the new things" \
  -o "None: all <n> lines leave the list" \
  --rec a --body -
```

```markdown
**<n> bugs, <n> new things. <Size>: <time> of agent work.**
Checked <Sat 26 Dec>: <n> of <n> lines seen. A yes checks the rest first.
**a** the bugs · **b** all <n> lines · **c** none

## Bugs: wrong today

- **B1 <Name>.** <Place>: <what they do and see>. **Right:** <what they should see>. (<how sure>, <size>)

## New: does not exist yet

- **N1 <Name>.** <Place>: <what happens without it>. **New:** <what they could do or see>. (<how sure>, <size>)

## If you say yes

- **Starts now:** one task. A line that is already fixed is dropped, and you are told.
- **Comes back to you:** going live, <what else in this group>.
- **Only some lines?** Press `f` and type them: `B1 B3 N2`. The others leave the list.
- **No answer:** nothing starts.
```

- **`<task>`:** the new task has no number yet. Use the open task this pick was made
  for, with its own title.
- **Question:** one sentence that starts with the place. All asks of one task
  share the title, so only the question tells them apart.
- **The a, b, c line:** the panel shows the choices' text under the body, so without
  it the reader scrolls to the end to learn what `a` means.
- **Only bugs, or only new things?** Drop the empty section and its count. Ask
  `<Place>: fix these <n> bugs?` (or `build these <n> things?`) with two choices,
  `Yes: start them` and `No: they leave the list`, and make the a, b line match.
  Only new things: no `--rec`, unless the next rule allows it.
- **`--rec`:** the bugs alone. New things are the user's taste, so recommend all
  only when they asked for that thing before, and say so in its line.
- **No option "only the lines I name":** picking it names nothing. That is what
  `f` is for.
- **Comes back to you** names what this group really holds: going live, money or
  paid calls, a message to a person, deleted data, a new rule, how a new thing
  looks, a line that turns out much bigger than here.

## One line of it

- **Order:** worst first. Lost data or money, then something false or unusable,
  then looks.
- **Name:** what goes wrong or what they get, five words at most. Reading only the
  bold names must be enough to choose.
- **Then:** the screen or place, and what a person does and sees there.
- **Right:** what they see once it works, never how to fix it.
- **Two panel rows** (92 columns): 170 characters at most, in one source line (the
  panel keeps every line break you type). No sub-bullets: with the choices open, the
  panel shows about 15 rows at a time.
- **Joining finds:** same kind and same screen, or a few small looks. The line
  takes the biggest size; a part we are less sure of says so in the brackets.
- **At most 12 lines.** More? Split by place into a second ask, or leave out the
  least harmful and say so in one last line: `**Left out:** <what>`.
- No tables and no code blocks in the body; 16 KB at most.

| Not this | This |
| --- | --- |
| "Premium" shown for a free start | the last step says "Premium", but the site starts free |
| menus ignore the phone's Back | pressing Back with a menu open leaves the page |
| raw HTTP_500 on the claim button | pressing **Claim** shows an error code, and nothing happens |

More of these under "Words and numbers" in [human-part.md](human-part.md).

No secret, client name or private id. A hole in security says what could happen,
not how to do it.

## After the answer

- **Yes to some or all:** `zen-board add "<title>" --project <p> --asked "<their
  typed words, or the text of the choice they picked>"`. Then `zen-board note <id>
  "From ask <ask id>: <lines>"`: the spec starts from `zen-inbox show <ask id>`.
- **On the list:** mark each line `taken: #<id>` or `dropped <day>`.
- **A question back:** the line failed. Answer, then rewrite it.

## Worked example

Ask 1274.27 again, with this form. It is answered: do not file it. One line of
the old one read "answering yes, no, yes clears the answers to the host's
questions". Bugs and new things were mixed, and nothing said what right looks
like. The answer: "define what is feature what is bug, and describe better".

```text
-q "Invite site: fix these 9 bugs, and build 3 new things too?"
-o "The 9 bugs: start them; the new things leave the list"
-o "All 12 lines: start the bugs and the new things"
-o "None: all 12 lines leave the list"
--rec a
```

```markdown
**9 bugs, 3 new things. Large: a day or more of agent work.**
Checked Sat 26 Dec: part of 1 of 12 lines seen. A yes checks the rest first.
**a** the bugs · **b** all 12 lines · **c** none

## Bugs: wrong today

- **B1 Guest's answers get lost.** Reply form: a guest who says yes, no, then yes loses what they told the host. **Right:** it is still there. (likely, small)
- **B2 Gift gets stuck.** Invite: a guest picks a gift, then presses "Not you?"; that phone can't give it back. **Right:** it still can. (likely, small)
- **B3 Video in the wrong language.** An English or Spanish invite gets a video in Portuguese. **Right:** it speaks the invite's language. (likely, medium)
- **B4 Removed address still shows.** Event page: the host removes their own web address, the old link stays. **Right:** the normal link is back. (likely, small)
- **B5 "Premium" on a free start.** New invite, last step: it says "Premium", but the site starts free. **Right:** it says "free". (likely, small)
- **B6 Gallery stays Portuguese.** In English or Spanish, design names stay Portuguese; "boda" finds nothing. **Right:** both work. (likely, names seen, small)
- **B7 Samples don't match.** A girl's video says "Téo", a boy's says "Lara"; a wedding design may show a child's party. **Right:** they fit. (likely, wedding not checked, small)
- **B8 PDF is awkward.** Invite PDF: buttons need two clicks; a photo group can split over two pages. **Right:** one click, photos together. (likely, medium)
- **B9 Small looks.** Design page cuts its big title; accented names look odd in shared links; PDF previews are hot pink. **Right:** as typed, real colors. (likely, small)

## New: does not exist yet

- **N1 Address with www.** Own address: www.name.com is refused; hosts must use one like invite.name.com. **New:** www works, on our other sites too. (likely, medium)
- **N2 Faster alarm for dead addresses.** Own address: guests can hit a dead link for a day before we notice. **New:** we notice in about an hour. (likely, small)
- **N3 Back closes menus.** Phone: Back ignores the top menu and help chat, left out on purpose in December. **New:** Back closes them first. (likely, small)

## If you say yes

- **Starts now:** one task. A line that is already fixed is dropped, and you are told.
- **Comes back to you:** going live, N1 before it touches the other sites, a line much bigger than here.
- **Only some lines?** Press `f` and type them: `B1 B3 N2`. The others leave the list.
- **No answer:** nothing starts.

**Left out:** names like "Sala 3" read as an age, a sister site that drops www without a word (goes with N1), and five details few people meet.
```
