---
name: docs-rebuild
description: >-
  Rebuild a repo's docs/ from scratch, or set them up for the first time, as
  short topic-sized files that agents and people start from: a docs/README.md
  index, a docs/WRITING.md rule set, a "Verified · Covers" header on every file,
  a docs-check script in CI, a minimal AGENTS.md and a user-facing README.md.
  Use when docs have grown long, stale or full of roadmaps and diaries, when a
  repo has no docs for agents, or when the user says "rebuild the docs",
  "clean up the docs", "migrate the docs", "set up docs for agents" or "our
  AGENTS.md is too long".
license: MIT
compatibility: >-
  Needs git. The bundled docs-check script needs Python 3.9 or newer; port it
  if the repo writes its tooling in another language.
metadata:
  author: kogical
  version: "1.0.0"
---

# Rebuild a repo's docs

Docs written as a project grows turn into a second codebase: long files that copy struct layouts, flag lists and call sequences, mixed with roadmaps, findings diaries and status tables, many of them no longer true. This skill replaces them with a small set of topic files, each saying what a part is for, where it lives and what would surprise someone reading the code, and adds a check that keeps them that way.

In one rebuild this took a repo from 1,898 lines and 24k words to 19 files with 691 lines and about 7k words, each checked against the code.

If the repo already has a `docs/WRITING.md`, it already follows this system: use `docs-upkeep` instead, and follow the repo's own rules where they differ from this skill.

## The shape you're building

```text
AGENTS.md            what nearly every agent needs, and a pointer to docs/README.md
CLAUDE.md            "@AGENTS.md" (only if the repo uses Claude Code)
README.md            user-facing: what it is, quick start, link to docs/README.md
docs/
  README.md          index: a "Where to look" task table and an "All files" list
  WRITING.md         the rules, including repo-specific ones
  overview/          architecture.md, decisions.md
  dev/               setup.md, and running, testing, scripts, readme.md as needed
  <topic>/           one folder per part of the system
scripts/docs-check.py  (or wherever the repo keeps tooling), run by lint/CI
```

Every file under `docs/` starts like this:

```markdown
# Threads and fibers

Verified: 2026-12-11 · Covers: `src/runtime.rs`, `src/fiber.rs`

How engine threads and fibers map onto native threads.
```

`Verified` is the date someone last checked the whole file against the code. `Covers` lists the paths whose change could make the doc wrong; `docs-check` warns when one of them has a newer commit. The index (`docs/README.md`) has a `Verified` date and no `Covers`.

## Steps

Work on a branch. The rebuild is one commit, so the old and new docs can be compared in one diff.

### 1. Inventory

- List every doc: `docs/`, root and nested `*.md` files, `AGENTS.md`, `CLAUDE.md`, and any agent rule files. Count them: `find docs -name '*.md' | xargs wc -lw`.
- Find everything that points at a doc path: `grep -rn "docs/" --exclude-dir=.git .` (code comments, scripts, CI workflows, READMEs, skills).
- Note non-Markdown files in `docs/` (brand assets, images, generated output). They move out (for example to `assets/`).

### 2. Sort every piece of content

Read the old docs in full and put each fact in one bucket:

| What it is | Where it goes |
|---|---|
| Holds now, and would surprise someone reading the code | A topic doc, rewritten short |
| Something the code or a command shows (struct layouts, offsets, call sequences, flag lists, recipe lists, generated import lists, variable lists) | Nowhere. The doc names the file or command instead |
| Open work: roadmap, TODO, audit backlog, "next", open questions | GitHub issues. Draft the list and ask the user before filing |
| A decision that looks odd without its reason, or an option already ruled out | `overview/decisions.md`, or a "Ruled out: ..., because ..." line in the topic doc. Only when it saves someone a dead end |
| History: status tables, "done" rungs, "dropped on" notes, branch logs, benchmark diaries | Deleted; it's in `git log` |
| Numbers that drift (timings, FPS, sizes, counts) | Dropped, or kept with a date and version when the number is the point |
| Rules for one file or area (README tone, a folder's conventions) | A doc for that area, not `AGENTS.md` |
| Rules nearly every agent needs on every task | `AGENTS.md` |

Check each fact you keep against the code now. Old docs are often wrong; a rebuilt doc that copies a stale fact is worse than none.

### 3. Plan the tree

- Folders by part of the system, files by what a reader wants to do: `host/rendering.md`, `tofu/state.md`, `ansible/gotchas.md`.
- Always `overview/architecture.md` (how the whole thing works and which folder does what) and `dev/setup.md` (machine setup and the everyday loop). Add `overview/decisions.md` when decisions or ruled-out options came out of step 2.
- One topic per file, at most 100 lines and 900 words. Plan to split before you write, not after.

### 4. Write `docs/WRITING.md`

Start from [references/writing-template.md](references/writing-template.md). Fill in the placeholders with the repo's real commands and paths, and replace `REPO_SPECIFIC_RULE` with rules the repo needs, or delete it. Examples from real rebuilds:

- A repo that hosts a fast-changing third-party binary: "Stamp client-specific facts. Anything read from a particular build says which: 'verified against `version-a18da18a` (0.750)'."
- An infrastructure repo: "No secrets, ever, and no values from decrypted files. Name the key, never its value." and "`host_vars/<host>.yml` is the list of what runs where; docs say why and what to watch for."

### 5. Write the topic docs

For each file:

- The header as above. List in `Covers` only the paths the doc actually describes; a folder is fine when the whole folder is the topic.
- Answer three questions: what is this part for, where does it live, what would surprise a newcomer. Point to the code by file, type or recipe name and say what it does in a line.
- One line per paragraph or list item, no hard wrapping. Tables for lookups, bullets for lists, prose for reasons. No emoji, no bold on every line, no marketing tone.
- Open the code (or run the command) for every sentence before you write it. Set `Verified` to today only when you've done that for the whole file.

### 6. Write the index

Start from [references/index-template.md](references/index-template.md). The "Where to look" table maps a task ("Touch fetch, WebSocket or audio") to a file; the "All files" list has every file by folder. `docs-check` fails on any doc missing from the index.

### 7. Add the check

- Copy [scripts/docs-check.py](scripts/docs-check.py) into the repo's tooling folder. If the repo writes its tooling in one language (for example TypeScript run by Bun), port it; keep the same checks.
- Set `MAX_TOTAL_LINES` and `MAX_TOTAL_WORDS` to the rebuilt size plus about 30%, so the docs can grow a little but not drift back.
- Add a `docs-check` task to the repo's task runner (`just`, `make`, `npm run`) and run it from the existing lint or CI task, so it runs on every PR.
- It errors on size limits, a bad header, a covered path that doesn't exist, broken relative links, non-Markdown files in `docs/` and docs missing from the index. It warns (exit 0) on covered paths with commits after the `Verified` date.

### 8. Fix every pointer

Update the paths found in step 1: code comments ("see docs/host.md"), scripts, CI workflows, READMEs and skills. Move assets out of `docs/` and fix their references (README images, scripts that read them).

### 9. Slim `AGENTS.md`

Keep only what nearly every agent needs on nearly every task: a one-line description of the repo, how to run checks, hard safety rules, secrets handling, naming rules. Everything else becomes a doc. Add these lines, adapted:

```markdown
- Keep this file minimal: only what nearly every agent working here needs. All technical detail goes in `docs/` (start at `docs/README.md`).
- When you touch `docs/`, follow `docs/WRITING.md`. When you change documented behaviour, update or delete the doc in the same commit.
- Before finishing: `<lint or CI command, which includes docs-check>`.
```

Rules for one file move to a doc for it. For example, "keep README.md user-facing, and load the copywriting skill before changing its wording" becomes `docs/dev/readme.md`, listed in the index as "Edit the user-facing `README.md`". If the repo uses Claude Code, `CLAUDE.md` holds just `@AGENTS.md`.

### 10. Slim the root README

The README is for users: what the project is, how to install or run it, and where to go next. Move layouts, recipe lists and internals into `docs/`, and end with a line like "Documentation starts at [docs/README.md](docs/README.md). Agents read [AGENTS.md](AGENTS.md) first." If the repo has a copywriting skill, load it before changing wording; pure link fixes don't need it.

### 11. Verify and commit

- Run the check: no errors. Stale warnings right after a rebuild mean a `Covers` path changed today after you set the date, or a date is wrong.
- Read `docs/README.md` as a newcomer: can every common task be found in one hop?
- Grep once more for old doc paths.
- Commit everything together, with the before and after size in the body:

```text
docs: rebuild docs/ by topic, add a writing guide and docs-check

The old docs had grown into a second codebase: <N> lines and <N>k words, with facts that no longer matched the code.

- Rewrite docs/ by topic (<folders>): <N> short files, <N> lines and ~<N>k words, each checked against the code.
- Drop <files>; open items are now issues #<a>-#<b>; decisions move to overview/decisions.md.
- Add docs/WRITING.md and a docs-check task (in <lint/CI>): size limits, a "Verified · Covers" header, link and index checks, and warnings when covered code changed after a doc was verified.
- Point code comments, scripts, READMEs and AGENTS.md at the new paths.
```

## Don't

- Don't keep an old fact because it might be useful. If an agent would find it faster in the code or a command's output, drop it.
- Don't file GitHub issues for old roadmap items without the user's go-ahead; list them first.
- Don't bump a `Verified` date without re-checking the whole file.
- Don't add a "last updated", changelog or history section to any doc.
