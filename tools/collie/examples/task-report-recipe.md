# Publish a Collie review report

Use this recipe from the Claude Code or Codex task terminal on the Rex host. Run the commands in the task's Git checkout so Collie can associate the report with the terminal and find its patch.

1. Inspect the diff and collect the changes worth reviewing. Group files when they support the same finding, such as an implementation and its regression test. Note the primary path, an exact line from the diff, and whether it comes from the old or new side.
2. Generate one link per finding with `collie-hq report-patch-link --html`. Use `--also-hunk FILE LINE SIDE TEXT` for each related hunk from the same patch, including other hunks in the primary file. Use `--also-file` when an entire related file matters. Use `--line-text` with a distinctive line from the primary hunk.
3. Write a short HTML overview covering the change, the findings, and verification. Publish it with `collie-hq publish-report` and leave the printed **Open task report in Collie** link in the terminal.

## Example for an unstaged change

This example links a retry policy change to its regression test. Replace the paths, line numbers, text, and summary with evidence from your diff. Omit the verification claim if you have not run the tests.

```sh
(
  set -eu
  cd "$(git rev-parse --show-toplevel)"
  draft_dir=$(mktemp -d)
  trap 'rm -f "$draft_dir/index.html"; rmdir "$draft_dir"' EXIT

  retry_link=$(collie-hq report-patch-link --worktree unstaged 'src/retry.py' \
    --line 6 --line-text 'return status == 429 or status >= 500' \
    --also-file 'tests/test_retry.py' --html)
  old_link=$(collie-hq report-patch-link --worktree unstaged 'src/retry.py' \
    --line 4 --side old --line-text 'return status >= 400' --html)

  cat > "$draft_dir/index.html" <<EOF
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>Upload retry review</title>
<h1>Upload retry review</h1>
<p>Retry rate limits and server errors. Return other client errors immediately.</p>
<ul>
  <li><a href="$retry_link">Review the new policy and its regression test</a></li>
  <li><a href="$old_link">Review the previous policy</a></li>
</ul>
<h2>Verification</h2>
<p>Retry tests passed for 404, 429, and 503.</p>
</html>
EOF

  collie-hq publish-report "$draft_dir/index.html"
)
```

Click **Open task report in Collie**. A finding opens Review at the linked hunk, with related files in the **Linked files** picker. A file-only link opens that file's complete diff. Use **Back to report** or **Command-[** to continue reading.

## Choose the patch source

| Where the changes are | Arguments before the file path |
| --- | --- |
| PR associated with the task | `'owner/repo#42'` |
| Staged changes | `--worktree staged` |
| Unstaged changes | `--worktree unstaged` |
| Untracked files | `--worktree untracked` |
| Committed changes before opening a PR | `--worktree committed --base refs/remotes/origin/main` |

For a PR, associate it with the current task using `collie-hq link-pr 'owner/repo#42'` if the task has no link yet. For committed changes, choose an existing base ref. The generated link pins the base and head commits.

Generate a separate link for each patch source when the finding spans staged, unstaged, or untracked changes. A grouped link can select files from one patch source.

Keep the report self-contained with HTML and inline CSS. For several pages or local images, use `collie-hq report-dir` and place the assets next to `index.html`. Publishing again from the same task updates its existing report link.
