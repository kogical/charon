---
name: docs-upkeep
description: >-
  Keep a repo's docs/ true while changing its code, in repos whose docs follow
  a docs/WRITING.md with "Verified: YYYY-MM-DD · Covers: `path`" headers: find
  the docs a change affects, update or delete them in the same commit,
  re-verify docs flagged as stale, and add, split or remove a doc. Use before
  finishing any change in such a repo, when docs-check prints stale warnings,
  or when the user says "update the docs", "are the docs still right" or
  "re-verify the docs". For a repo without this system, use docs-rebuild.
license: MIT
compatibility: Needs git.
metadata:
  author: kogical
  version: "1.0.0"
---

# Keep docs true while the code changes

These repos keep short topic docs under `docs/`, indexed from `docs/README.md`, with rules in `docs/WRITING.md` and a docs-check task that enforces the mechanical ones. The repo's `WRITING.md` wins where it differs from this skill; read it before your first docs edit in a session.

A doc that is wrong is worse than no doc: agents trust it over the code. So docs change in the same commit as the code they describe.

## Before finishing a code change

1. List the paths you changed: `git diff --name-only <base>` (or `git status` before committing).
2. Find the docs that cover them. A doc covers a path when its `Covers` line names the path or a folder above it:

   ```bash
   grep -rn "^Verified:" docs/ | grep -F '`src/net'
   ```

   Also grep `docs/` for names you changed or removed (files, functions, recipes, flags, env vars), since body text can mention code its `Covers` line doesn't list.
3. Read each doc you found and fix every sentence your change made wrong. Delete sentences that no longer hold; don't mark them "(old)" or "(removed)".
4. If you now have to explain something new that would surprise a reader of the code, add it in the doc's style: one line, pointing at the file or recipe. If the code or a command already shows it, don't.
5. Run the repo's docs check (often `just docs-check`, or part of `just lint` / `just ci`). It must report no errors.

Leave `Verified` alone unless you re-checked the whole file against the code, not only the lines you edited.

## Re-verifying a stale doc

docs-check warns when a covered path has commits after the doc's `Verified` date. For each warning:

1. See what changed: `git log --since=<verified date> --stat -- <covered path>`.
2. Read the whole doc against the current code, not only against those commits. Open every file, recipe or command it names.
3. Fix what's wrong, then set `Verified` to today. If nothing was wrong, still set it to today; the check was the point.
4. If a covered path no longer belongs to the doc's topic, drop it from `Covers`.

Re-verify in a separate commit from feature work unless the feature changed that doc: `docs: re-verify <files> against <what changed>`.

## Adding, splitting or deleting a doc

- Before adding: would an agent find this faster in the code or by running a command? Is it true for every build, or only today's? Will someone keep it current? If any answer is no, don't add it, or make it shorter.
- A new file goes in the topic folder it belongs to, starts with `# Title`, a blank line, the `Verified · Covers` line and a one-sentence summary, and is added to both the "Where to look" table and the "All files" list in `docs/README.md`.
- Over 100 lines or 900 words: split by topic, or cut. Don't raise the limit.
- When the docs' total limit is hit, cut before raising it, and raise it only with the user's agreement.
- Deleting: remove the file, its index entries, and every link to it (`grep -rn "<file>.md" .`).

## Never write

- Plans, TODOs, "next steps", status reports or open questions: they go to GitHub issues.
- History: "changed in", "previously", "updated on", "dropped on". It's in `git log`.
- What a command prints: flag lists, recipe lists, generated lists.
- Numbers that drift, unless the number is the point and carries a date and version.
- Secrets or values from secret files. Name the key, never its value.

## README.md and AGENTS.md

- `README.md` is user-facing. If the repo has a doc for editing it (often `docs/dev/readme.md`), follow it; that usually means loading a copywriting skill before changing wording.
- `AGENTS.md` holds only what nearly every agent needs. A rule for one area goes in that area's doc, not there.
