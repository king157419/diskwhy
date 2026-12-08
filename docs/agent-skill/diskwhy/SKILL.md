---
name: diskwhy
description: Free up space on a Windows C: drive safely with the DiskWhy command line (`diskwhy`, installed by `npm i -g diskwhy`; or diskwhy-cli.exe). Use when the user says the C drive / system disk is full, asks what is taking space or what keeps growing, wants caches or junk cleaned, wants automatic background cleanup, or mentions DiskWhy / C 盘满了 / C 盘又满了 / 清理 C 盘 / 磁盘空间不够. Scans read-only, explains every big item (rules + optional LLM for unknown folders), dry-runs, and only deletes after the user agrees.
---

# DiskWhy: clean the C: drive safely

`diskwhy` scans a drive, explains every big item with a curated rule library (plus an optional LLM for folders the
rules don't know), and cleans through guard rails (protected paths, tier gates, in-use / running-program /
recently-modified checks, action log). Full reference: `docs/CLI.md` in the DiskWhy repo. Run `diskwhy --help` if unsure about a flag.

Command name: `diskwhy` (npm package `npm i -g diskwhy`) or `diskwhy-cli.exe` (same flags; on PATH or `<repo>\target\release\`).
If neither exists, offer to install it with `npm i -g diskwhy`.
No admin rights needed. Always pass `--json` and parse stdout (one UTF-8 JSON document); progress is on stderr.
Always pass a subcommand (`scan`, `clean`, ...): running bare `diskwhy` with no arguments in a terminal opens the interactive full-screen screen meant for humans.

## Workflow (do not skip steps)

1. **Scan** (read-only, about 1 minute for a full C: drive):
   `diskwhy scan --json`
   Read `drive.free_bytes` / `drive.total_bytes`, `totals.safe.cleanable_bytes`, `totals.review.cleanable_bytes`, and `candidates`.
   Big folders the rules don't know are in `ai_items` (each with an `ai` guess: `what`, `owner`, `lose`, `confidence`,
   `safe_to_delete` yes|no|unsure) when the LLM is configured; `ai.status == "not_configured"` means it isn't.
   You can identify those folders yourself too (look inside them); either way they are **never** cleaned by DiskWhy —
   tell the user what they are and let the user decide, or point to the owning app's own cleanup setting.

2. **Show the user** a short table in their language:
   - Free space now.
   - The **safe** list (`tier == "safe"` and `cleanable == true`): `label`, `cleanable_bytes` (human-readable), `comes_back`; and the safe total.
   - Optionally the biggest **review** items (`tier == "review"`) separately, with `lose_label` / `lose` — clearly marked as "needs your decision". Do not propose them for deletion on your own.

3. **Dry run** what the user wants (nothing is touched):
   - Safe tier: `diskwhy clean --safe --json`
   - Specific items: `diskwhy clean --ids id1,id2 --json`
   Report `totals.will_delete_bytes`, the per-item `dest` (delete / recycle / stash), `refused`, items with `blocked`,
   and skipped files grouped by `skipped_by_reason` (e.g. in use by which `processes`, modified in the last 30 min).
   Suggest closing the named programs if many files are in use; never close programs yourself.

4. **Ask for explicit agreement.** Only after the user clearly says yes, run the **same command with `--yes`**:
   `diskwhy clean --safe --yes --json`

5. **Report** from `result`: `freed_bytes` (space actually freed on the drive), counts `ok` / `skipped` / `failed`,
   `by_dest`, top skip reasons, and `log_path` (and `manifest_path` if something went to the stash).
   Exit code `3` after `--yes` is normal (some files skipped); `2` means nothing was done.

## Automatic background optimisation (only when the user asks for it)

- `diskwhy auto --dry-run --json` — preview what the daily job would do: growth alerts (`growth.alerts`: folders that grew ≥ 1 GB in 7 days, with `what` / `hint`), safe items it would move (`clean.items`, `clean.stashed_bytes`), AI guesses for unknown big folders.
- `diskwhy auto --install [--time 12:30] [--threshold-gb 10]` — registers a per-user Windows scheduled task (daily + after logon, no admin). Ask the user first: it is a standing change. `diskwhy auto --uninstall` removes it.
- What the job does: moves **only safe-tier** items to a stash on **another drive** (`<drive>\DiskWhy暂存区`, restorable in the DiskWhy app, purged after 7 days), never deletes directly, never touches review/keep/unknown; skips cleaning when there is no other fixed drive. Shows a Windows toast only when free space is below the threshold, a folder grew fast, or ≥ 1 GB was freed.
- `diskwhy status --json` — last run: `lines[]` (ready-to-show Chinese summary), `report` (full JSON), `task_installed`.

## LLM for folders the rules don't know (optional)

- `diskwhy setup --show --json` — current state (key masked).
- `diskwhy setup --provider glm --key <KEY>` — 智谱 GLM-4.7-Flash, free (the user creates the key at open.bigmodel.cn). Other providers: `qwen` (阿里百炼 qwen-flash, very cheap), `deepseek`, `custom --base-url U --model M`. A test request runs before saving; exit 2 = not saved.
- Never invent, fetch or reuse a key on your own: ask the user to paste it. `diskwhy setup --off` disables.
- Results are cached on disk, so repeated scans only ask about new folders. `--no-ai` skips it; `--ai-budget SECS` (default 90) caps the time.

## Hard rules

- Never run `clean --yes` without the user's agreement to that specific dry-run result.
- **Never pass review-tier ids unless the user named those items themselves.** Review items are never deleted directly
  (`--to delete` is refused for them); they go to the recycle bin (default) or the stash (`--to stash`).
- Never try to work around a refusal (keep-tier, protected, unknown, tool-only): explain the reason and, if given, the `how_detail` (e.g. a built-in tool or command the user can run).
- Do not delete files by hand (Remove-Item, del, rm) as a substitute for DiskWhy.
- If unsure what a folder is: `diskwhy explain "<path>" --json` (shows `tier`, `what`, `lose`, `cli_refusal`, `candidate_id`).
- `--yes` runs can take minutes; do not kill the process midway.

## Exit codes

`0` ok, `1` usage error (fix the command), `2` nothing done / refused (read `error` / `refused` / `warnings`), `3` partial.
