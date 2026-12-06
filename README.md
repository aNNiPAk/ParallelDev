# ParallelDev

ParallelDev is a small native Windows application for running several Git worktrees in parallel. Each environment gets an isolated `R:\` that points to its own worktree, while the primary checkout and the user's current branch stay untouched.

## Stack

- Rust 2024, target `x86_64-pc-windows-msvc`;
- GPUI Kit 0.7.1 (GPUI Component, matching GPUI runtime and Lucide SVG assets);
- native Windows file/folder pickers through `rfd`;
- direct Win32 process, Job Object, shell, and device-mapping APIs through `windows-sys`;
- `git.exe` (commands are compatible with Git 2.24);
- `serde_json` settings in `%LOCALAPPDATA%\ParallelDev\settings.json`;
- `CreateProcessWithLogonW`, DOS-device mappings, and Job Objects for isolated processes.

The main UI and the internal process host are modes of the same native executable. The workspace worker uses standard threads and channels; GPUI owns its rendering and event runtime.

## Build and test

On a Windows machine with the Rust MSVC toolchain and Visual Studio Build Tools/Windows SDK (including the FXC shader compiler):

```powershell
cargo test --locked --all-targets
cargo build --locked --release --target x86_64-pc-windows-msvc
target\x86_64-pc-windows-msvc\release\parallel-dev.exe --self-test
```

For the LLVM + local `.xwin` SDK setup, `scripts/build-rust.ps1 -Mode test`, `-Mode clippy` and `-Mode release` configure the compiler and resource tools. The release mode copies the exe into `artifacts/rust`. Set `GPUI_FXC_PATH` to your Windows SDK's `fxc.exe` if it is not installed in the standard SDK location.

`--self-test` launches two concurrent isolated sessions and verifies that their root and child processes see different contents through the same `R:\` drive letter.

The release profile enables size optimization, LTO, one codegen unit, symbol stripping, and abort-on-panic. The desktop app and its internal process host share one native executable. The GitLab cache CLI is an optional companion:

```text
artifacts\rust\ParallelDev.exe
artifacts\rust\parallel-dev-cache.exe
```

GitHub Actions runs formatting checks, tests, Clippy, and a Windows x64 release build. Both executables are available together in the workflow run artifacts. Run the isolation self-test separately on a local Windows machine.

Pushing a version tag (for example, `v1.0.0`) publishes both executables to GitHub Releases after the Windows checks pass.

## UI

The GPUI main window uses a compact single-repository dashboard. Environment cards use the library's GroupBox container and Tag status components. Buttons, dropdown menus, tooltips, inputs, selects, checkboxes, tabs, dialogs, forms and notifications all come from GPUI Kit. Quick Fix and Settings use the library's dialog surface; settings are split into Workspace, Applications, Actions and Shared paths tabs.

Use the theme button to switch between the library's light and dark themes. Icons use the bundled Lucide SVG set. There is no application-specific widget toolkit or raster icon collection.

New environment offers a searchable list of existing local branches; branches already checked out in another worktree are excluded. New branch and Quick Fix retain a name input and provide a searchable base-branch selector containing local and remote-tracking branches (for example `origin/master`, excluding symbolic remote HEAD aliases). A missing local default selects its remote counterpart only when exactly one exists; otherwise select a base explicitly. Invalid bases are rejected before creating a worktree. Refresh reloads locally available refs; it does not fetch. Fetch in your Git client first if a remote branch is not listed.

The UI sends commands to the framework-independent workspace worker in `src/app.rs`. Git, worktree operations, process launching/stopping, shared paths and run-result persistence execute outside the UI thread. The worker publishes snapshots that GPUI views render; view entities hold only presentation and form state. Run `ParallelDev.exe --settings <test-settings.json>` to use an isolated test configuration.

## Project preparation

### GitLab metadata cache

Run the console utility in the primary checkout or any of its worktrees:

```powershell
parallel-dev-cache configure --server https://gitlab.example.org --project 42 --job metadata
parallel-dev-cache restore --worktree .
parallel-dev-cache save --worktree .
```

`configure` prompts for a GitLab access token with read API access and stores it in Windows Credential Manager. For CI, supply it via `PARALLELDEV_GITLAB_TOKEN`. Server, numeric project ID and job name are saved per repository. Set **Settings → Preparation → Metadata ZIP** to `gitlab` to use the same backend in ParallelDev. Mark the matching generator commands **Skip when metadata ZIP was restored**.

Restore checks the local cache first, then successful pipelines at the worktree's exact commit, and selects the configured job's artifact ZIP. Standalone restore preserves differing existing files. Run `save` after successful generation. Exit codes are 0 for success, 2 for no matching artifact, and 1 for errors including authentication or conflicting output. Only a missing artifact triggers configured fallback generation for a clean checkout in GitLab mode.

The optional **Metadata ZIP** field accepts an absolute local/UNC path or HTTPS URL with a `{commit}` placeholder, e.g. `\\build-server\artifacts\{commit}\metadata.zip`. For a clean checkout, preparation first checks the shared local cache for the repository, preparation profile and commit. It imports only `Client/pg/ts/**/*.d.ts` and files under `Server/Metadata/Pas`. In each applicable generator command, select **Skip when metadata ZIP was restored**. If retrieval fails, enabled generators run in order. When all marked generators are required and succeed on a clean input checkout, their outputs can populate the cache. Local changes at preparation start require generation. ZIP import uses the existing replacement confirmation and backup workflow.

Settings → Preparation configures an optional project profile. Existing settings keep preparation disabled. Enable it after selecting your dependencies repository and reviewing the file rules and commands. New Environment and Quick Fix then offer a checked **Prepare environment** option. Existing environments can be prepared from More → Prepare / repeat preparation.

Preparation initializes submodules, reads `Build/deps.ver` from the selected environment (`vMajor.Minor.Patch`), resolves the exact dependency tag commit, and creates a temporary detached dependencies worktree under `%LOCALAPPDATA%\ParallelDev\DependencyWorktrees`. It copies libraries before removing that checkout through Git. The source dependencies checkout, its HEAD, and local changes are preserved. **Fetch dependency tags** is an explicit menu action; preparation does not fetch automatically.

Ordered file rules select the primary checkout, dependencies checkout, or current environment as source. Copy supports individual files and directory-content merges. Top-level filters accept `*.dll`, `*.so`, and `*.so.*`. Runtime hardlinks are restricted to files within the same environment; failures fall back to copies and are reported. Junction rules explicitly share a primary-checkout directory. Preparation rejects traversal, `.git`, submodule overlap, destination overlap with configured shared paths, reparse-point traversal, and conflicting file outputs from different rules.

Matching files/links are reused. Unmodified files previously managed by preparation can be updated. Divergent user files require **Review replacement → Back up and replace**; **Keep existing content** declines without replacing the file. A changed source or destination invalidates the confirmation. Replacements retain backups beside the worktree, outside its tree, in `.ParallelDev-backups-<environment-id>`, with `restore.txt` instructions. Backups and files absent from a newer dependency version are never automatically deleted. A failed placement restores the object it moved aside. Arbitrary commands can have their own effects and do not have automatic rollback.

Enabled commands run sequentially inside the environment's isolated virtual drive. Working directories are relative to that environment; blank means its root. Set the Bash executable explicitly for `.sh` generators and `npm.cmd` for npm commands. `.cmd`/`.bat` commands are launched through `cmd.exe`. Each step has its own log, elapsed time and exit code. Required failures stop preparation; optional failures produce **ReadyWithWarnings**. npm installation is never enabled implicitly.

Process hosts explicitly inherit the application's Unicode environment block, including its PATH and toolchain variables. A preparation command keeps its own exclusive environment guard until all tracked descendants finish, even if the requesting UI exits. A new preparation waits for that previous command to finish.

**Fill from worktree-tools example** previews the rules before replacing the editable profile. It adds the five dependency-copy rules, per-environment runtime hardlinks, optional document copies, and disabled packages/cef junctions. Both generators and both npm install commands are initially disabled and require executable configuration. The archive and its Bash configuration are not executed.

For the `devai-master-skills` layout, choose **Use company-dev example…** instead. It distributes runtime libraries to `Embedded/Bin`, `Company/Server/Bin`, `Company/Bin` and `Share/Libraries/rpc/Gen/RpcCodeGen`. Select the local dependencies Git repository (not the skills directory). Only sources named by enabled dependency rules are checked out from the pinned commit. The profile does not install agent instructions or change Git ignore rules in the main repository.

Preparation has separate NotPrepared, Preparing, NeedsConfirmation, Ready, ReadyWithWarnings, Failed and Unknown states. During preparation, launches/builds and mutating environment operations are blocked only for that environment; other environments remain usable. Stop tracked applications before repeating preparation. Manual editor/terminal launches remain available after a failure. Build/scripts and automatic startup wait for successful preparation. Changes to project HEAD, dependency-version contents or profile invalidate readiness on Refresh/background checks and before Build/scripts.

Results, profile snapshots, managed-file hashes/link sources, conflicts and backup paths are stored in the settings directory's `Preparation` folder (normally `%LOCALAPPDATA%\ParallelDev\Preparation`); logs remain beside the executable. More → Preparation details shows current steps, logs and backups. Interrupted preparation becomes Unknown after restart. Exclusive Windows file handles prevent concurrent preparation of one environment across application instances; operations on a dependencies repository's worktree metadata are serialized.

`--scenario-test <path-to-git.exe>` exercises a generated backend/npm frontend project and a separate dependencies repository with two tags using **Git 2.24.0.windows.1**. It covers concurrent versioned preparation, repeated runs, conflicts and stale confirmations, backups, missing tags, junction protection, worker responsiveness, recovery, ordered generators, explicit offline npm installation, npm script working directory, logs and failing exit codes. Fixture repositories are retained under the temporary directory for inspection.

The real-Git unit fixture expects `.tools/git-2.24/portable/cmd/git.exe`. The full executable scenario also requires Node.js and `npm.cmd` on the application's PATH; its generated npm project has no external package dependencies. The build helper supports `-Mode debug` for running this scenario before a release build.

Settings uses native folder pickers for repository/worktree/action directories and native file pickers for Git, Delphi, VS Code, and Terminal executables. VS Code is started with a worktree-specific `--user-data-dir`; Explorer intentionally opens the physical worktree path.

`VS Code Client` and `VS Code Server` open separate editor instances at `R:\Client` and `R:\Server` inside the selected environment. In Settings → Applications, change these repository-relative folders (for example `./Client` and `Backend`) or choose them with the native folder pickers. Each editor target has its own user-data directory; missing folders are reported for the selected worktree. Opening the repository root remains available in the environment's More menu. Both targets use the configured VS Code / Insiders executable.

Builds and scripts are configurable per action. Pin frequently used actions onto environment cards; other actions remain in the `More` menu, where each action's last result and log are available. npm script names are discovered from the configured repository's `Client/package.json`. A selected script is re-checked in each worktree branch and runs as `npm.cmd run <script>` with `R:\Client` as its working directory. ParallelDev never runs `npm ci` or installs dependencies automatically. Existing Build settings migrate to the first Build action.

Git clean/change counts and action summaries are shown on each card. Git status refreshes in the background every 10 seconds and when Refresh is requested. Per-action logs are written beside the executable; action results are stored under `%LOCALAPPDATA%\ParallelDev\action-results.json`. A run interrupted by an application restart is restored as `Unknown`.

`Initialize submodules` is enabled by default in Workspace settings and can be overridden in the creation dialog. After `worktree add`, ParallelDev checks the new branch's `.gitmodules` and runs `git -C <worktree> submodule update --init --recursive` as a separate preparation step. The environment stays Not ready until all submodules match that branch's recorded commits; failures leave the worktree intact, show an error, and prevent automatic startup. Existing worktrees are checked in the background; use More → Initialize / update submodules to prepare or retry them. Build/script actions are blocked until preparation is complete; editors and Terminal remain available for inspection. Submodule paths (including their ancestors and descendants) cannot be shared via junctions/hard links, and initialization refuses existing junctions/symlinks in submodule paths. Git 2.24's submodule/worktree limitations still apply, including possible refusal to remove a worktree containing submodules; ParallelDev does not force removal or discard their contents.

Settings lets you add shared folders and individual files with native pickers. When creating an environment, folders use NTFS junctions and individual files use hard links. File links require the primary checkout and worktree to be on the same volume. This is useful for immutable dependency trees or runtime libraries such as `ThirdParty\Runtime` and `Bin\runtime.dll`; keep build outputs and generated directories private to each worktree. Linked files and folders are the same underlying data in both worktrees.

Use the environment menu's `Shared paths…` item to inspect configured links. An existing worktree copy is distinguished from a linked file; relinking asks for confirmation before replacing it with the primary checkout's file. Divergent replacements are recorded in the diagnostic log.

Runtime logs are written directly beside the executable: daily `ParallelDev-YYYYMMDD.log` files and per-action `ActionName-*.log` files. The executable directory therefore must be writable. Rust panics record their message, source location and backtrace before termination. Native file/folder pickers run asynchronously on a separate Windows COM thread; their opening and completion/cancellation are recorded in the daily log.

See [verification](docs/verification.md), [device-map findings](docs/device-map-findings.md), and [application behavior](docs/application-behavior.md) for implementation details.
