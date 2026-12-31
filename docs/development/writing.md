# Writing docs and UI text

[Developer guide](README.md)

## Where each kind of text belongs

| Text | Where | Lifetime |
| --- | --- | --- |
| Rules for all work | [`AGENTS.md`](../../AGENTS.md) | Permanent; short |
| Setup, build, test and measurement how-tos | `docs/development/` | Current |
| What a test or fixture checks | Its code and failure messages; a guide names it in one line | Current |
| How one engine works and why it was built that way | One page per engine, listed under [Engines](../README.md#engines) | Current |
| How the code works, contracts and formats | `docs/architecture.md`, `internals/`, `reference/`, `ui/` | Current |
| Performance targets and results | [`PERFORMANCE_TARGETS.md`](../PERFORMANCE_TARGETS.md) and the tier tables in `performance/` | Current numbers only |
| A plan for work in progress | `docs/development/<plan>.md` | Deleted when the work lands |
| Research and design decisions | `docs/history/` | Kept; claims apply to when written |
| Progress, handoffs, validation reports, investigations, logs, measurement dumps, port inventories | Not committed: `artifacts/` or `*.local.md` | Local |

- Edit a guide in the same commit when your change makes it wrong or changes how
  someone builds, tests or extends the code. Don't add a sentence per fix; the
  commit message and tests record it. A guide that disagrees with the code is a
  bug; the code wins.
- When a plan's work lands, move its lasting decisions into the guides and delete
  the plan. Results go in commit messages and, for performance, the tier tables.
- A history record describes the design when it was written. Check the code
  before relying on it.
- State each rule once, in the guide that owns it, and link to it from elsewhere.
- An engine's page names its algorithms, gives their equations and constants, and
  says what each choice replaced and what it costs. Each key part opens with a
  diagram, drawn with [`kit.py`](../assets/engine/kit.py) in one SVG for both themes.
  The [whitepaper](../engineering.md) sets the tone and level of detail. Every new
  guide gets a line in the [index](../README.md).

## Style

- Plain, concise, present tense. Explain what happens and why.
- Start a guide with a link to its parent index on line 3.
- Use tables for inventories and bold lead-ins for rule lists.
- Name the device, build and date for a measurement, and keep measurements out
  of guides except the tier tables. Guides state what the code does, not what was
  or wasn't verified.
- Name devices by brand and model, such as Wacom MovinkPad 11, never by serial
  number.
- No session narration ("the user asked", "this session"), local paths, dates
  in file names, marketing tone or emojis.
- Commands, paths, flags and test names must exist. Check them when you write
  them and when you change what they refer to.

## User-facing copy

Everything an artist reads must follow the website's
[writing guide](https://github.com/capyatelier/capycanvas-web/blob/main/site/WRITING.md):
UI text, this README, the AppStream release notes, store listings, the website
and the manual. Its section 6 lists the patterns that make text read as machine
written, with examples, and its section 12 sets the voice and structure of
release notes. Check every draft against both before you show it to anyone or
commit it.

Write from the artist's point of view, not as a summary of what we built. A
summary starts from the changelog and describes the product (where it runs, what
it supports, which parts changed). Start from the artist's work and say what this
change does for it: "Now you can draw on the go, directly on your iPhone and
Android", not "or in your phone's browser". For each line, ask whose point of
view it takes. Keep a product detail only when it changes whether the reader can
use the feature. The checks below judge how a sentence is written and whether
it's true; neither asks whose point of view it takes.

These are the patterns drafts fall into most often:

| Pattern | Fix |
| --- | --- |
| A sentence names features and the next sentences repeat them with details | Attach each detail to the thing it describes and say it once |
| Two unrelated facts balanced in one sentence, or an "it … it's also … and it" chain | One fact per subject; drop "too", "also" and "even if" |
| A feature as the subject of a vague verb: covers, gives, handles … better | Say what we did or what the artist gets |
| A true detail picked because it was easy to describe | Read the change and lead with what an artist notices |
| A verb or condition chosen to keep an unverified claim technically true | Verify the plain claim or leave it out |
| Device models, megapixels or "X instead of Y" in prose | One multiplier in prose; measurements in a chart |
| Words from the code, or words with two meanings ("the format is stable") | Say what the artist sees or can rely on |
| A homemade phrase in place of a word artists already use ("will keep opening" for "compatible") | Use the everyday word; plain means the word people say, not avoiding familiar terms |
| A feature named without its place in the app, or a menu command written up as a tool | Check the app; use its label and menu path, such as Edit ▸ Flat All Areas |
| A verb that doesn't match what changed ("include pen pressure"), or a share nobody measured ("most of the work") | Check the code; use the verb for what happens, and state the intent instead of an unmeasured number |

Rewrite a failing passage's structure; trimming words doesn't fix it. A passage can read well and still be wrong, so check every name, place and verb against the app and the code as well. Release
notes are written in the owner's voice: first person plural, plain, personable
and to the point, keeping the owner's own phrasing where it is accurate.

## README voice

The README explains why the people making Capy Canvas care about it. Its
subjects come from their experience, influences, opinions and ambitions. An
account of discovering digital drawing, doing comic work or seeing HDR photos
on a phone gives a feature a reason to enter the story. Starting with a feature
and inventing a personal reason for it reverses that process.

### Detecting a mismatch

| Ask | What to look for |
| --- | --- |
| Where did this subject come from? | A feature chosen to fill a section, with a generic benefit added afterward. Use an observation or intention the author actually supplied. |
| Could the sentences be shuffled without losing anything? | A list disguised as a paragraph. A story develops a thought; an inventory belongs in the feature table. |
| What does the author think about this? | Neutral descriptions with an occasional “we” added. Preserve the author's actual tastes and judgments. |
| Did we invent an experience? | An imagined sketchbook habit, favorite app or development anecdote presented as project history. Ask for missing history or leave it out. |
| Does this explain something the reader needs explained? | Definitions of familiar art tools, descriptions already visible in the screenshot, or details included only because they are implemented. |
| Is this sentence here to sell or reassure? | Generic promises, repeated invitations to try the app, or praise for ordinary behavior. |
| Are we manufacturing informality? | Deliberate errors, added slang, forced fragments or equal-length paragraphs with the same tidy ending. |

### Revising the README

- Preserve passages the author has marked as finished, including their spelling
  and punctuation. Edit only the agreed sections.
- Carry forward the author's subjects and connections. The engineering section
  should explain how we pursue the ambitions introduced earlier; contributing
  should give people a way to participate in the community described there.
- Name influences when the author names them. Keep personal judgments personal;
  check technical, historical and comparative claims separately. A claim doesn't
  become established because it makes a good story.
- Let the point determine the length. A thought can take one sentence or several
  paragraphs. Don't add a moral, benefit or summary to finish every paragraph.
- Preserve natural repetition, asides and changes of pace. Rough grammar isn't
  what makes the voice personal. Strong words such as “magic” can express a real
  reaction; a mechanical word blacklist cannot judge that.
- Keep inventories, setup and license text factual and brief. They don't need an
  origin story. Link detailed mechanisms to the engineering whitepaper.

These checks apply to README prose. The manual and UI text have different jobs.

## UI text

Write for a painter, not an engineer, and for every platform.

- Say what the artist can't rely on, why in their terms, and the one thing that
  fixes it. Say nothing when nothing needs fixing.
- Use one word per thing and only terms the app already teaches. Show a
  meaningful value, such as a colour profile and depth, not decoder or GPU
  terminology.
- Name real places, such as the operating system's display settings. Say "your
  operating system" when it is the one acting, and "Capy Canvas can't tell" when
  the app lacks the information, so each sentence is true on every platform.
- Scope each claim to the current screen and hedge only facts the app cannot know.
- No metaphors, personification, invented tasks or reassurance nobody asked for.
- Use one term per operation (Grow and Shrink, not Expand and Contract); other
  words can be search aliases. Name things by their visible names, such as "Hide
  Tool Set panel".
- End a command that opens a dialog or prompt with "…". Tooltips read
  "Label (Shortcut)".
- An unavailable command gives its specific reason, not a generic one.
- Don't add settings, menu items, placeholder items for missing features, or
  instructional hint text in panels and dialogs to solve a problem that better
  behaviour would solve.

Menu labels, command names and availability text are defined in shared Rust, so
every host shows the same words. Catalog messages use semantic identities and
complete sentences with named arguments; keep user text literal. Follow the
[localization guide](../ui/localization.md) when adding or translating shared
copy.

## Handoffs

A handoff prompt states the goal, key pointers into the docs and code, the
constraints and how to tell the work is done, including the [diff
review](../COMMIT_GUIDE.md#review-the-diff). Keep it short, don't restate the
docs, and name the tablet by brand and model or by tier.
