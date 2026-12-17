# Writing docs

Verified: YYYY-MM-DD · Covers: `CHECK_SCRIPT_PATH`

Rules for everything under `docs/`. `CHECK_COMMAND` (part of `LINT_COMMAND`) enforces the mechanical ones.

## What the docs are for

The docs are where an agent or person starts, not a second codebase. Each one should answer three questions: what is this part for, where does it live (files, recipes), and what would surprise someone reading the code for the first time. Leave everything else to the code.

## Rules

1. **One topic per file, at most 100 lines and 900 words.** If it doesn't fit, split it by topic or cut it. A new file goes in the topic folder it belongs to, and in the tables in [README.md](README.md).
2. **Header:** the `# Title`, then a metadata line, then one sentence saying what the file covers. The metadata line is ``Verified: YYYY-MM-DD · Covers: `path`, `path` ``: the date someone last checked the whole file against the code, and the files or folders it describes. Bump the date only after re-checking, not for any edit. `CHECK_COMMAND` warns when a covered path has commits newer than the date. History goes in `git log`, not in the file.
3. **Point to the code, don't copy it.** Name the file, type or recipe (`EXAMPLE_FILE`, `EXAMPLE_RECIPE`) and say what it does in a line. No struct layouts, call sequences, variable lists or argument lists that the source already shows.
4. **Don't write what a command prints.** Flag lists (`--help`), recipe lists (`TASK_LIST_COMMAND`) and generated data go stale in the docs and stay right in the tool.
5. **Only what holds now.** No plans, roadmaps, TODO lists, audit backlogs, status reports, "next session" notes or diaries. Open work goes to GitHub issues. Keep a "ruled out, and why" note only when it saves someone from repeating a dead end.
6. **No numbers that drift** (timings, sizes, counts) unless the number is the point and is dated, e.g. "about 140 s to compile (v1.4, Ryzen 7 7700)". Fixed values from config are fine.
7. **Change the doc with the code.** A commit that changes documented behaviour updates or deletes the doc in the same commit. A doc you can't keep accurate is better deleted.
8. **Plain, short sentences.** One line per paragraph or list item (no hard wrapping), so line counts stay honest. Tables for lookups, bullets for lists, prose for reasons. No bold-for-emphasis on every line, no emoji, no marketing tone.
9. **Relative links only**, and they must resolve (`CHECK_COMMAND` checks).
10. REPO_SPECIFIC_RULE

## Before adding a section, ask

- Would an agent find this faster by reading the code or running a command? Then skip it.
- Is it true for every build, or only today's? If only today's, stamp it or drop it.
- Will someone remember to update it? If not, make it shorter until they will.
