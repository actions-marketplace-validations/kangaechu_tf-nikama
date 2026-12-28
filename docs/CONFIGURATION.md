# Configuration guide

[日本語版](CONFIGURATION.ja.md)

What nikama does and the settings that shape it. For a flat list of every
input, key and variable with its default see [PARAMETERS.md](PARAMETERS.md);
for settings grouped by what you want to achieve see
[USE_CASES.md](USE_CASES.md); for the workflow skeleton see the
[README](../README.md#quick-start).

- [Run modes](#run-modes)
- [How a run works](#how-a-run-works)
- [Commit statuses](#commit-statuses)
- [Projects](#projects)
  - [Generating projects](#generating-projects)
  - [Dependencies](#dependencies)
  - [Base branch filter](#base-branch-filter)
  - [Local modules](#local-modules)
  - [OpenTofu](#opentofu)
- [Customising workflows](#customising-workflows)
  - [Steps](#steps)
  - [`run:` steps](#run-steps)
  - [Environment variables and redaction](#environment-variables-and-redaction)
  - [Commands per event](#commands-per-event)
- [AWS credentials](#aws-credentials)
- [Comment commands](#comment-commands)
  - [Wakeup word](#wakeup-word)
  - [Extra arguments on comments](#extra-arguments-on-comments)
  - [Draft pull requests](#draft-pull-requests)
- [PR locks](#pr-locks)
- [Lock and plan storage providers](#lock-and-plan-storage-providers)
- [Apply requirements](#apply-requirements)
- [Auto-merge and branch protection](#auto-merge-and-branch-protection)
- [PR comments](#pr-comments)
  - [Comment modes](#comment-modes)
  - [Time zone](#time-zone)
  - [Outdated plan comments](#outdated-plan-comments)
- [Manual runs](#manual-runs)
- [Drift detection](#drift-detection)
  - [Slack](#slack)
  - [GitHub Issue](#github-issue)
- [Security](#security)
  - [Who can run commands](#who-can-run-commands)
  - [Trusting the configuration](#trusting-the-configuration)
  - [Restricting providers](#restricting-providers)
  - [What protects against whom](#what-protects-against-whom)
  - [Release asset verification](#release-asset-verification)
- [Running the binary directly](#running-the-binary-directly)
  - [Environment variables](#environment-variables)
  - [Validating locally](#validating-locally)
  - [Exit codes](#exit-codes)

## Run modes

The action's `mode` input selects one of three modes.

| Mode | Trigger | What it does |
|---|---|---|
| PR mode (`mode` empty, the default) | `pull_request`, `issue_comment` | Plans on push and applies from comments. Locks, plan storage, PR comments and commit statuses belong to this mode. |
| Manual (`mode: manual`) | `workflow_dispatch` | Runs plan / apply / destroy for one project (see "[Manual runs](#manual-runs)"). |
| Drift detection (`mode: drift-detection`) | `schedule` | Plans every project and reports differences to Slack or a GitHub issue (see "[Drift detection](#drift-detection)"). |

An event PR mode does not handle, such as `push` or `workflow_run`, is
ignored with exit code `0`. Unless stated otherwise, the rest of this document
describes PR mode.

## How a run works

1. The event is mapped to commands through the `workflow_configuration` of
   each project's workflow (defaults: push → `nikama plan`, close / merge →
   `nikama unlock`; see "[Commands per event](#commands-per-event)"). Draft
   pull requests run nothing by default.
2. Impacted projects are computed from the PR's changed files.
3. One run comment is posted immediately with every project as *pending*, and
   the commit status is set to *pending*.
4. PR locks are checked for all projects up front and taken (see
   "[PR locks](#pr-locks)").
5. Before an apply, each project's `apply_requirements` are checked against
   the PR (see "[Apply requirements](#apply-requirements)").
6. Plans run in parallel (`concurrency.max_parallel`); applies run level by
   level in dependency order. The comment is edited as projects finish.
   An apply always uses a plan file: the stored one when plan storage is
   configured (a missing stored plan fails the job instead of applying blind),
   otherwise a plan produced immediately before the apply, whose summary is
   shown in the comment. What happens to the rest when an apply fails is
   described under "[Dependencies](#dependencies)".
7. The commit status is set to success / failure (see
   "[Commit statuses](#commit-statuses)"). `auto_merge` merges the PR when
   every apply succeeded (see
   "[Auto-merge and branch protection](#auto-merge-and-branch-protection)").

## Commit statuses

nikama sets two commit statuses, with the same context names as Digger:
`digger/plan` and `digger/apply`. Both are *pending* when a run starts and
success / failure when it ends.

- A push that impacts no project sets both `digger/plan` and `digger/apply`
  to success.
- A plan run in which no project has changes also sets `digger/apply` to
  success, so either can be used as a required check without blocking PRs
  that have nothing to apply.
- Both are statements about the whole commit, so a run that covers only part
  of the impacted projects (`-p` / `-d`, or a plan restricted with arguments
  after `--`) never sets them to success: an apply of a subset leaves
  `digger/apply` pending.
- When a pull request does impact projects but an event runs nothing for
  them, both contexts are left as they are rather than being set to success.

Make these commit statuses, not the nikama workflow job, the required checks
in branch protection (see
"[Auto-merge and branch protection](#auto-merge-and-branch-protection)" for
why).

## Projects

A project is one Terraform / OpenTofu root module named by `dir`, paired with
a `workspace` (default `default`). The same `dir` can be registered several
times with different workspaces. The keys of `projects[]` are listed in
[PARAMETERS.md](PARAMETERS.md#projects).

### Generating projects

`generate_projects` registers every directory that contains `*.tf` or
`*.tofu` files as a project. It can be combined with `projects`.

```yaml
generate_projects:
  blocks:
    - block_name: services
      include: "services/**"
      exclude: "services/_shared/**"
      workflow: default
```

- Directories named `modules` and hidden directories (`.terraform`, ...) are
  not scanned. With `traverse_to_nested_projects: false` discovery does not
  descend into a directory that is itself a project.
- `include` / `exclude` are globs matched against the directory (`dev/**`
  and `dev/**/*.tf` both work). Use either the top-level `include` /
  `exclude` or `blocks`, not both. A block without `include` is an error; a
  top-level configuration without `include` generates nothing.
- The project name is the directory with `/` replaced by `_` (`dev/vpc` →
  `dev_vpc`; the repository root is `root`).
- Generated projects have no `depends_on` and no `branch`, and their
  `apply_requirements` are `[mergeable]`. `workflow`, `workspace`, `opentofu`,
  `include_patterns` / `exclude_patterns`, AWS credentials and drift filters
  are set per block.
- `block_name` is what the `block-filters` input of drift detection selects
  on.
- Discovery always reads the checkout: directories added by a pull request
  are found even with `config-ref` set.

### Dependencies

List the projects that must be applied first in `depends_on`. Cycles are a
configuration error.

```yaml
projects:
  - name: network
    dir: infra/network
  - name: app
    dir: infra/app
    depends_on: [network]
```

- **Impact**: with `dependency_configuration.mode: hard` (the default), a
  change to a project also impacts, and therefore plans, every project that
  depends on it directly or transitively. With `soft` the dependencies only
  order applies.
- **Apply order**: the dependency graph is split into levels and applied
  level by level. Within a level, `concurrency.apply_parallelism` (default
  `1`) applies run at once. Plans ignore dependencies and run
  `concurrency.max_parallel` (default `4`) at a time.
- **On failure**: `dependency_configuration.on_failure` decides.
  `skip_dependents` (the default) reports every project that depends on the
  failed one, directly or transitively, as *skipped* with the failed project
  named, while unrelated projects in later levels still apply. `abort` skips
  every later level instead (applies already running in the failing level
  finish), and `continue` applies dependents anyway. Applies that already ran
  are never rolled back.

```yaml
dependency_configuration:
  mode: hard
  on_failure: skip_dependents
concurrency:
  max_parallel: 4
  apply_parallelism: 1
```

### Base branch filter

A project's `branch` is a regular expression matched against the pull
request's base branch (the branch the PR merges into, not the PR's own
branch). A project whose `branch` does not match is not impacted by that pull
request: no plan on push, and `-p` / `-d` on a comment do not select it (the
comment explains why). Downstream `depends_on` projects are filtered the same
way. The same directory can be registered twice with different workspaces:

```yaml
projects:
  - name: app-staging
    dir: infra/app
    workspace: staging
    branch: ^develop$
  - name: app-prod
    dir: infra/app
    workspace: prod
    branch: ^(main|release/.*)$
```

The match is unanchored, so write `^main$` rather than `main` when `main`
must not also match `maintenance`. Manual and drift runs have no pull
request and ignore the filter.

### Local modules

A project that uses a module from elsewhere in the repository is not impacted
when only that module changes, unless the directory is listed in
`include_patterns` by hand. `autoplan_modules: true` does that automatically:
the `*.tf` / `*.tofu` files of each project directory are scanned for
`module` blocks whose `source` is a local path (`./...` or `../...`), the
referenced directories are followed transitively, and a change anywhere under
them impacts the project.

```yaml
autoplan_modules: true
```

Only string-literal sources are recognised; registry, git and HTTP sources,
`*.tf.json` files and directories that do not exist in the checkout are
ignored. The scan reads the checkout, so with `config-ref` it follows the
pull request's own module references, which can only widen the set of
impacted projects. `generate_projects` never turns a `modules` directory
into a project, so the two work together.

### OpenTofu

`opentofu: true` on a project runs `tofu` instead of `terraform`. Blocks of
`generate_projects` take the same key. Install `tofu` on the runner (for
example with `opentofu/setup-opentofu`). Everything else (plan files, locks,
`allowed-providers`, discovery of `*.tofu` files) works as for Terraform.

```yaml
projects:
  - name: app
    dir: infra/app
    opentofu: true
```

## Customising workflows

`workflows.<name>` defines the steps and environment variables of the plan
and apply stages; a project picks one with `workflow`. The `default` workflow
always exists, and `null` means the built-in steps (plan = `init`, `plan`;
apply = `init`, `apply`). The keys are listed in
[PARAMETERS.md](PARAMETERS.md#workflowsname).

```yaml
workflows:
  default: null
  with_vars:
    env_vars:
      state:
        - name: AWS_REGION
          value: ap-northeast-1
      commands:
        - name: TF_VAR_api_key
          value_from: API_KEY
    plan:
      steps:
        - init:
            extra_args: ["-upgrade"]
        - plan:
            extra_args: ["-var-file=env.tfvars"]
        - run: "echo plan finished for $PROJECT_NAME >> $NIKAMA_OUT"
    apply:
      steps:
        - init
        - apply
```

### Steps

There are four kinds of step, `init`, `plan`, `apply` and `run`, written as a
bare name or with `extra_args`. `extra_args` are passed to that command as
they are.

- The plan stage needs a `plan` step; the project fails when no plan file was
  produced. An `apply` step inside the plan stage is ignored with a warning.
- The apply stage applies the plan file. Without plan storage, the plan stage
  runs immediately before the apply to produce it.
- `destroy` (manual runs only) has no stage of its own: it runs `init`, with
  the `extra_args` of the apply stage's first step when that is `init`, and
  then `destroy`.
- When `TF_PLUGIN_CACHE_DIR` is set, `init` steps run one at a time to avoid
  races on the plugin cache.
- When the project's `workspace` is not `default`, the workspace is selected
  (or created) after `init`.

### `run:` steps

`run:` executes an arbitrary shell command in the project directory. The
default shell is `bash -eo pipefail`; `shell:` changes it. A non-zero exit
fails the project.

Whatever the command writes to the file named by `$NIKAMA_OUT` is appended to
the project's row in the PR comment as "additional output". The variables
available (`$NIKAMA_PLANFILE` after the plan step, `$PROJECT_NAME`,
`$PROJECT_DIR`, `$PR_BRANCH`, ...) are listed in
[PARAMETERS.md](PARAMETERS.md#variables-available-to-run-steps).

Because a `run:` step executes whatever command a pull request brings along,
with the job's credentials, `allow-run-steps: false` can forbid them (see
"[Trusting the configuration](#trusting-the-configuration)").

### Environment variables and redaction

`env_vars.state` goes to `init` (the state backend), `env_vars.commands` to
`plan` / `apply` / `destroy` and `run:` steps. Each entry has a `name` and
either a literal `value` or `value_from`, the name of an environment variable
of the workflow job. Variables nikama sets itself (`TF_CLI_CONFIG_FILE`,
`TF_DATA_DIR`, `TF_IN_AUTOMATION`, ...) win over entries of the same name.

A stage's `filter_regex` is a regular expression whose matches in that
stage's output are replaced with `<REDACTED>` in the log and in the PR
comment. The output of `run:` steps and the contents of `$NIKAMA_OUT` are
covered too.

```yaml
workflows:
  default:
    plan:
      filter_regex: 'password = ".*"'
      steps: [init, plan]
```

### Commands per event

`workflow_configuration` lists the commands to run for each GitHub event.
They are written like comments, and the wakeup word may be a configured one
or a default. As on comments, `destroy` is refused.

| Key | Default | When |
|---|---|---|
| `on_pull_request_pushed` | `[nikama plan]` | PR opened, reopened, pushed or marked ready for review |
| `on_pull_request_closed` | `[nikama unlock]` | closed without merging, or merged into a branch other than the default branch |
| `on_commit_to_default` | `[nikama unlock]` | merged into the default branch |
| `on_pull_request_to_draft` | `[]` | converted to draft; while `allow_draft_prs` is `false`, an empty list means `nikama unlock` for the impacted projects |

`skip_merge_check: true` in the same workflow skips the `mergeable`
requirement of `apply_requirements` for that workflow's projects.

## AWS credentials

The credentials obtained by the workflow's
`aws-actions/configure-aws-credentials` step are used for locks, plan storage
and, when a project has no settings of its own, for Terraform. To run
Terraform with a different IAM role per project, give the project (or
`generate_projects` and its blocks) an `aws_role_to_assume`.

```yaml
projects:
  - name: app
    dir: infra/app
    aws_role_to_assume:
      aws_role_region: ap-northeast-1
      state: arn:aws:iam::123456789012:role/tf-state
      command: arn:aws:iam::123456789012:role/tf-apply
```

- nikama calls `AssumeRoleWithWebIdentity` with the GitHub Actions OIDC token
  (which needs `id-token: write`) and uses the `state` role for `init` (the
  state backend) and the `command` role for `plan` / `apply` / `destroy`.
  Either one may be left out.
- The `state` credentials are passed to `init` as
  `-backend-config=access_key=...` arguments, redacted in the log, so both
  the plan and the apply stage must start with `init`. The `command`
  credentials are passed through the environment.
- `aws_cognito_oidc` obtains credentials from a Cognito identity pool
  instead of STS. Combined with `aws_role_to_assume`, each role is assumed
  with `AssumeRole` using the Cognito credentials (`session_duration` is the
  session length); without it, the Cognito credentials are used as they are.
  On this path the `state` credentials go through the environment too, so
  there is no requirement to start with `init`.

The keys are listed in [PARAMETERS.md](PARAMETERS.md#aws_role_to_assume).

## Comment commands

A PR comment is treated as a command when its first non-empty line starts
with a wakeup word.

| Comment | Effect |
|---|---|
| `nikama plan` | plan every impacted project |
| `nikama plan -p <project>` | plan selected projects; `-p` may be repeated, `-d <dir>` selects by directory. Projects that are not impacted cannot be selected |
| `nikama plan --no-lock` | plan without taking locks (see "[PR locks](#pr-locks)") |
| `nikama plan -- <args>` | pass arguments allowed by `allowed_plan_args` to `terraform plan` (see "[Extra arguments on comments](#extra-arguments-on-comments)") |
| `nikama apply` / `nikama apply -p <project>` | apply every, or the selected, project |
| `nikama lock` | take the locks without planning (`-p` / `-d` select) |
| `nikama unlock` | release every lock this PR holds; with `-p` / `-d` only the selected projects |
| `nikama help` | show the command list |

`nikama destroy` cannot be run from a comment; it is reserved for manual
runs. Commands are only accepted from users with write access to the
repository (see "[Who can run commands](#who-can-run-commands)").

### Wakeup word

By default both `nikama` and `digger` are accepted (case-insensitive).
`wakeup_word` replaces that list, so set it when another bot in the repository
reacts to the same words or when you prefer a shorter one:

```yaml
wakeup_word: tf            # only `tf plan`, `tf apply`, ...
# or several; the first one is used in help texts and comment footers
wakeup_word: [tf, nikama]
```

Each word must be a single token without whitespace. `workflow_configuration`
entries and the manual-mode `command` input accept the configured words as
well as the defaults, so `digger plan` keeps working there. Like every other
key, `wakeup_word` is read from the trusted configuration when `config-ref` is
set, so a pull request cannot change which comments start a run.

### Extra arguments on comments

Everything after `--` on a comment command is passed to `terraform plan`,
after the `extra_args` of the workflow's plan step and without environment
expansion:

```
nikama plan -p app -- -target=module.vpc
nikama plan -p app -- -replace=aws_instance.web
nikama plan -- -refresh=false
```

The feature is off until `nikama.yml` lists what may be passed. Every
argument is checked on its own against the patterns, where `*` matches any
run of characters, so write values in the `-flag=value` form:

```yaml
allowed_plan_args:
  - "-target=*"
  - "-replace=*"
  - "-refresh=false"
```

An argument outside the list, or any argument while the list is empty, is
refused with a comment and nothing runs. Like every other key,
`allowed_plan_args` is read from the trusted configuration when `config-ref`
is set. Leave out anything that changes where state lives or how it is
locked (`-state=`, `-lock=false`, `-backend-config=`).

The arguments go to every selected project, so pair `-target` and
`-replace` with `-p`; a project where the address does not exist fails on its
own row. `--no-lock` can be combined with `--`.

How `apply` picks them up depends on plan storage:

- With plan storage, the stored plan already carries the targeting, so
  `nikama apply` applies it as it is; the run comment notes the arguments the
  plan was produced with. `nikama apply -- ...` is refused, as Terraform
  does not accept planning options together with a saved plan.
- Without plan storage, `apply` plans immediately before applying, so give
  it the same arguments: `nikama apply -p app -- -target=module.vpc`.

### Draft pull requests

With `allow_draft_prs: false` (the default) a draft pull request runs nothing
and takes no locks: pushes to it are ignored, converting an open pull request
to a draft releases its locks (`converted_to_draft`), and comment commands
other than `nikama unlock` are refused until it is marked ready for review.
Marking it ready (`ready_for_review`) counts as a push and plans.

```yaml
allow_draft_prs: false
```

With `true`, drafts are treated like any other pull request.

## PR locks

PR locks keep two pull requests from changing the same project at the same
time. A lock is per project and records the pull request number.

- Locks are checked for all projects up front and taken in configuration
  order. If any project is held by another open PR, no new lock is taken: the
  held projects are reported as *locked by #N*, the others as skipped, and
  only projects this PR already holds still run.
- On close / merge and on a bare `nikama unlock`, every lock the PR still
  holds is released, not only those of the currently impacted projects.
  `auto_merge` releases them in the run that merged the PR.
  `nikama unlock -p <project>` releases only that project's lock, and
  `nikama lock` takes the locks of the impacted (or `-p` / `-d` selected)
  projects without planning.
- A lock held by a different open pull request is never released this way; a
  lock left behind by a closed pull request is taken over by the next PR that
  needs the project.
- `nikama unlock` on a closed PR needs the workflow to check out
  `refs/pull/N/head`, as the quick-start workflow does.

`pr_locks` decides when a lock is taken:

- `on_plan` (the default, also `true`) locks on the first plan, so one pull
  request holds a project from its first plan until it is closed or merged.
  A plan that finds no changes has nothing to apply and gives its lock back
  at the end of the run.
- `on_apply` lets every pull request plan freely and locks only on `apply`,
  which then holds the project until close / merge or `unlock` (later plans
  of the same PR keep it). With `on_apply`, add `undiverged` to
  `apply_requirements` so a pull request cannot apply a plan that lacks
  changes another pull request already applied and merged.
- `disabled` (also `false`) never locks.

```yaml
pr_locks: on_apply
```

A plan can skip locking altogether: `nikama plan --no-lock` on a comment, or
a pull request carrying the label named in `no_lock_label` (set it to the
label your Renovate / Dependabot configuration adds). Such a plan runs even
for projects held by another PR and releases any lock this PR holds for the
planned projects, so a pull request that only needs a look at its plan, for
example a Terraform or provider version bump across every directory, blocks
nobody. `nikama apply` takes the locks as usual; a stored plan is still bound
to the commit it was produced from.

```yaml
no_lock_label: dependencies
```

## Lock and plan storage providers

PR locks and plan files live in your own cloud account. The lock provider is
chosen with `lock-provider`, plan storage with `upload-plan-destination`; the
two are independent, and plan storage may be left off (an apply then plans
immediately before applying). With plan storage, the plan reviewed in the
comment is what gets applied, and a plan produced from a different commit is
refused.

### AWS: DynamoDB locks (default)

`lock-provider: aws` (the default) keeps locks in a DynamoDB table named by
`lock-table` (default `DiggerDynamoDBLockTable`, shared with Digger). nikama
creates the table on first use, so the role needs `dynamodb:DescribeTable`
and `dynamodb:CreateTable` besides `dynamodb:GetItem`, `dynamodb:Query`,
`dynamodb:UpdateItem` and `dynamodb:DeleteItem` on the table. If you would
rather not grant `CreateTable`, create the table yourself: partition key `PK`
(string), sort key `SK` (string), on-demand capacity.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: aws            # the default, may be omitted
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

### AWS: S3 locks

`lock-provider: s3` keeps everything in S3 and needs no DynamoDB permissions.
Lock objects are created with `If-None-Match: *`, so two runs cannot both
take the same project. The role needs `s3:PutObject`, `s3:GetObject`,
`s3:DeleteObject` and `s3:ListBucket` on the lock bucket, which can be the
plan bucket.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: s3
          aws-lock-bucket: my-lock-bucket
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

Server-side encryption of stored plan files is configured with the
`upload-plan-destination-s3-encryption-*` inputs.

### Google Cloud: Cloud Storage

Replace the AWS credentials step with `google-github-actions/auth` and point
the action at Cloud Storage buckets. The service account needs
`roles/storage.objectUser` on both buckets. Lock objects and plan files are
compatible with Digger's `gcp` providers.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: gcp
          google-lock-bucket: my-lock-bucket
          upload-plan-destination: gcp
          upload-plan-destination-gcp-bucket: my-plan-bucket
```

### No locks

`lock-provider: noop` (or `pr_locks: disabled` in `nikama.yml`) runs without
locks. Use it only where two pull requests can never touch the same state.

## Apply requirements

Before an apply, each project's `apply_requirements` are checked against the
PR. Each value is enforced independently:

- `mergeable`: GitHub reports the PR as mergeable. When branch protection
  reports it as *blocked*, the required reviews must be in place and every
  required check run or status other than nikama's own must have passed, so
  that a required `digger/apply` check does not block itself. A workflow's
  `workflow_configuration.skip_merge_check: true` drops this requirement
  alone.
- `approved`: at least one approving review from a user with write access
  other than the author and no outstanding "changes requested"; reviews from
  other users are ignored, as branch protection ignores them.
- `undiverged`: the branch is not behind its base.

The default is `[mergeable]`; a closed, unmerged PR is always rejected.
Manual and drift runs have no pull request and skip the check.

```yaml
projects:
  - name: app
    dir: infra/app
    apply_requirements: [approved, mergeable, undiverged]
```

## Auto-merge and branch protection

With `auto_merge: true`, nikama merges the PR at the end of a run in which
every apply succeeded and releases the locks the PR held. A project whose
apply was skipped because its plan had no changes counts as applied. The
merge method is `auto_merge_strategy` (`squash`, the default, `merge` or
`rebase`).

```yaml
auto_merge: true
auto_merge_strategy: squash
```

The merge is made with the token the action runs with. By default that is
the workflow's `GITHUB_TOKEN`, so the merge is made by `github-actions[bot]`,
and two branch protection settings on the base branch reject it:

- **Restrict who can push to matching branches** (or a ruleset that limits
  who can push or bypass). Merging counts as a push, and the GitHub Actions
  identity behind `GITHUB_TOKEN` cannot be added to that list. GitHub answers
  `405` with "You're not authorized to push to this branch" and the log shows
  `auto-merge: merge failed`. Neither more `permissions:` nor "Allow
  specified actors to bypass required pull requests" change this.
- **Require status checks to pass** with the nikama workflow job itself as a
  required check. The job cannot finish before it merges, so GitHub answers
  "Required status check ... is expected". Require the `digger/apply` commit
  status instead: nikama sets it to success before merging.

The workaround for the first case is to merge as a GitHub App, which can be
put on the allow list:

1. Create a GitHub App (organisation or user settings → Developer settings)
   with repository permissions **Contents: read and write**, **Pull
   requests: read and write**, **Commit statuses: read and write** and, for
   drift detection with `drift-github-issues: true`, **Issues: read and
   write**. No webhook is needed.
2. Install the app on the repository, then add it to "Restrict who can push
   to matching branches" (branch protection) or to the bypass list (ruleset)
   of the base branch.
3. Store the App ID and private key as repository secrets and mint an
   installation token at the start of the job. Pass it as `github-token`;
   nikama uses it for every GitHub API call, not only the merge. A workflow
   example is in
   [USE_CASES.md](USE_CASES.md#merge-automatically-after-a-successful-apply).

The workflow `permissions:` block then only matters for `id-token: write`
(cloud credentials); the app token carries its own permissions. Unlike
`GITHUB_TOKEN`, a merge made with an app token triggers `push` workflows on
the base branch, so a workflow that applies after merge runs as usual.
A personal access token of a user on the allow list works the same way, but
ties the merge to that person's account.

## PR comments

Results are reported in PR comments. A comment has a heading with the
command, a link to the run and the start time; a table with each project's
status and its add / change / destroy / replace counts (plus an import column
when any project imports); a collapsed plan or apply output per project; the
additional output of `run:` steps; notes; and a footer with the commands.
Long output is truncated with a link to the job log.

### Comment modes

`comment.mode` selects the unit of a comment:

- `single` (the default): one comment per run, edited as projects finish.
  When it would exceed GitHub's comment limit (65,536 characters), it is
  split into several comments with the table in the first one. Each project's
  output is guaranteed a minimum share; beyond that, splitting is preferred
  over truncation.
- `per_project`: one comment per project per run.
- `latest`: a single comment overwritten by every run, so the PR only ever
  shows the latest run.

```yaml
comment:
  mode: single
  show_empty_plans: table
```

`comment.show_empty_plans` decides how projects without changes are shown:
`table` (the default) keeps just the row, `hide` drops the row too, and
`details` includes the plan output.

The action's `reporting-strategy` input (Digger's names: `comments_per_run`,
`per_project`, `latest_run_comment`) selects the same modes, but a
`comment.mode` written in `nikama.yml` wins.

### Time zone

Set `timezone` to an IANA time zone name to display the start time of PR
reports (plan, apply and other commands) in your local time:

```yaml
timezone: Asia/Tokyo
```

For example, `2026-01-15 18:30 UTC` is displayed as `2026-01-16 03:30 JST`.
The default is `UTC`. Invalid names fail configuration validation. Daylight
saving time is handled automatically for regions that use it. This applies
to every comment mode. Lock timestamps and Terraform / OpenTofu output are
unchanged.

### Outdated plan comments

In `comment.mode: single` and `per_project`, a completed plan run collapses
older plan comments as **outdated** after publishing its final report. Every
project recorded in an older comment must have a successful replacement plan
(`changes`, `state only` or `no changes`) in the new run. A partial re-plan keeps comments
that still contain results for other projects. Split comments are treated as
one report scope; per-project comments can be hidden independently.

Only older, completed nikama plan comments by the same GitHub account are
eligible. Apply comments and running reports stay visible. `latest` continues
to update its existing comment in place. Comments produced before scope
metadata was introduced stay visible because their full project scope cannot
be verified (empty plans may have been omitted from the table).

Collapsing uses GitHub GraphQL `minimizeComment` with `OUTDATED`; comments
remain available to expand. If the token cannot minimize a comment, nikama
logs a warning and leaves the Terraform result unchanged.

## Manual runs

A `workflow_dispatch` workflow can run `plan`, `apply` or `destroy` for one
project. `destroy` is only available in this mode. Pass `mode: manual` and
the `command` and `project` inputs to the action; a workflow example is in
[USE_CASES.md](USE_CASES.md#run-plan--apply--destroy-by-hand).

- `command` is `nikama plan` / `nikama apply` / `nikama destroy` (`digger
  ...` works too) and `project` is a project name from `nikama.yml`. Both are
  required.
- There is no pull request, so locks, plan storage, `apply_requirements`,
  the `branch` filter, PR comments and commit statuses are not used. An
  apply plans immediately before applying, and the plan and apply output goes
  to the job log.
- The configuration is read from the checkout regardless of `config-ref`.
- `destroy` runs `init` (with the `extra_args` of the apply stage's first
  step when that is `init`) and then `terraform destroy`.

To try this outside GitHub Actions, set the same environment variables
(`NIKAMA_MODE=manual`, `NIKAMA_COMMAND`, `NIKAMA_PROJECT`) and run
`nikama --local` (see
"[Running the binary directly](#running-the-binary-directly)").

## Drift detection

A `schedule` workflow with `mode: drift-detection` plans every selected
project and reports the ones with changes. A workflow example is in
[USE_CASES.md](USE_CASES.md#detect-drift-on-a-schedule-and-get-notified).

**Selected projects** are narrowed in this order. Projects with
`drift_detection: false` are excluded. With the `block-filters` input, only
projects from the named `block_name`s of `generate_projects` are selected.
The top-level and per-project `drift_include_patterns` /
`drift_exclude_patterns` are globs matched against the project's `dir`. The
`branch` filter is not used.

Drift runs use neither locks nor plan storage and read the configuration
from the checkout regardless of `config-ref`. The exit code is `8` when any
plan or any notification failed.

**The notification target** is either Slack or a GitHub issue; when both are
configured, Slack is used. Without a target, drift mode exits with code `8`.

### Slack

With `drift-detection-slack-notification-url` set to an incoming webhook,
one message is sent per drifted project.

````
<@U012AB3CD> Please check the drift.
:warning: *Drift detected:* `prod-network`  (+1 ~2 -0 ±1)
*Repository:* acme/infra  ·  *Directory:* `infra/prod/network`  ·  *Workspace:* default

➕ `aws_security_group_rule.allow_https`
🔄 `aws_instance.bastion`
♻️ `aws_db_parameter_group.main`

```
  # aws_db_parameter_group.main must be replaced
-/+ resource "aws_db_parameter_group" "main" {
      ~ family = "postgres15" -> "postgres16" # forces replacement
  ...
... (truncated)
```
Full plan: <https://github.com/acme/infra/actions/runs/123|Workflow run>  ·  Fix: comment `nikama apply -p prod-network` on a PR touching this project
````

- The first line is `drift-slack-notification-prefix`; it may
  contain mentions in the `<@U012AB3CD>` form.
- Up to 20 resources are listed and the plan is an excerpt. For the whole
  plan, set `drift-slack-full-plan: true`: it follows this
  message, split over several messages.
- A project whose plan failed gets the same shape of message starting with
  `:x: *Drift check failed:*`, with the tail of the error.
- When at least one project drifted or failed, a last message sums up the
  run.

````
:bar_chart: *Drift check summary:* acme/infra  —  12 projects checked
:warning: 2 drifted: `prod-network` (+1 ~2 -0 ±1), `prod-db` (+0 ~1 -0 ±0)
:x: 1 failed: `staging-eks`
:white_check_mark: 9 clean
<https://github.com/acme/infra/actions/runs/123|Workflow run>
````

### GitHub Issue

With `drift-github-issues: true`, one issue titled "Drift detected in
project: <name>" is opened per drifted project (`issues: write` is needed).
Its body looks like this.

````markdown
## :warning: Drift detected in `prod-network`

| | |
|---|---|
| Repository | `acme/infra` |
| Directory | `infra/prod/network` |
| Workspace | `default` |
| Changes | `+1 ~2 -0 ±1` (3 resources) |
| Last detected | 2026-11-29 00:05 UTC · [workflow run](https://github.com/acme/infra/actions/runs/123) |
| First detected | 2026-11-27 00:04 UTC |

### Plan summary

| Resource | Action |
|---|---|
| `aws_security_group_rule.allow_https` | ➕ create |
| `aws_instance.bastion` | 🔄 update |
| `aws_db_parameter_group.main` | ♻️ replace |

<details><summary><b>prod-network</b> · plan output (+1 ~2 -0 ±1)</summary>

```terraform
  # aws_db_parameter_group.main must be replaced
  ...
```
</details>

### How to fix

- **Apply the code**: open a pull request that touches `infra/prod/network` and comment `nikama apply -p prod-network` on it.
- **Keep the live state**: change the code to match, or revert the manual change, then wait for the next drift check.
````

- An open issue with that title and all the labels from
  `drift-github-issue-label` (default `digger`) has its body updated. The
  first detection time is kept, and a comment notes the day the change
  counts differ from the previous check. The issue is not closed
  automatically when the drift disappears.
- A project whose plan failed gets an issue titled "Drift check failed in
  project: <name>", handled the same way. `drift-github-issues-on-error:
  false` logs failures instead.

## Security

### Who can run commands

A run executes the pull request's `nikama.yml` and Terraform code (providers
included) with the workflow's credentials, so starting one is equivalent to
running code in the repository. Comment commands (`nikama plan`, `nikama
apply`, ...) are therefore only accepted from users whose repository role is
`write`, `maintain` or `admin`, checked through the collaborator permission
API at run time. A command from anyone else is answered with a short comment
and the workflow exits 0. `nikama help` is answered for everyone.

The `if:` guard in the README quick start is only an optimisation that avoids
starting a runner for comments from outside the repository: `COLLABORATOR`
and `MEMBER` include read-only users, so the permission check inside nikama
is the one that counts.

`pull_request` events need no such check: GitHub gives workflows triggered by
pull requests from forks a read-only token and no OIDC token, and branches in
the repository itself can only be pushed by users with write access.

### Trusting the configuration

By default `nikama.yml` is read from the checkout, which on pull request runs
is the pull request's own version. Two inputs tighten that:

- `config-ref: default` reads the configuration from the repository's default
  branch (or any other git ref) through the GitHub API, so a pull request runs
  with the reviewed configuration: `run:` steps, workflows, `apply_requirements`
  and `aws_role_to_assume` cannot be changed by the PR itself. Changes to
  `nikama.yml` take effect once merged; a PR that adds a new project is
  planned after it lands. `generate_projects` still discovers directories in
  the checkout. The input only applies to pull request runs; manual and drift
  runs read the checkout.
- `allow-run-steps: false` refuses any configuration that contains a `run:`
  step, from whichever source it was read.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          config-ref: default
          allow-run-steps: "false"
```

### Restricting providers

`terraform plan` runs provider binaries, so a pull request that adds a
provider (`hashicorp/external`, anything from another registry or namespace)
runs code of its choosing with the job's credentials. `allowed-providers`
limits what can be installed:

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          allowed-providers: "hashicorp/aws, hashicorp/random, app.terraform.io/myorg/*"
```

Entries are provider source addresses, `namespace/type` meaning
`registry.terraform.io/namespace/type`, and `*` may replace any whole
segment. nikama turns the list into a Terraform CLI configuration
(`provider_installation` with a `direct` method and that `include` list) and
passes it to every `terraform` / `tofu` invocation through
`TF_CLI_CONFIG_FILE`. `init` then refuses any provider outside the list,
including providers required by child modules, before anything is
downloaded or executed. Built-in providers (`terraform_data`) are unaffected.

- `nikama.yml` may also carry a top-level `allowed_providers:` list. It can
  only narrow the workflow input: entries not covered by `allowed-providers`
  are ignored with a warning, and a list with nothing left is an error.
  Without the workflow input the `nikama.yml` list applies on its own, which
  is only meaningful together with `config-ref`.
- An existing CLI configuration (`TF_CLI_CONFIG_FILE`, `~/.terraformrc`,
  `~/.tofurc`) is kept and extended. If it already has a
  `provider_installation` block (a filesystem or network mirror), put the
  `include` list there instead and leave `allowed-providers` unset.
  `TF_PLUGIN_CACHE_DIR` keeps working.

### What protects against whom

| Trigger | PR author | What runs their code | Protection |
|---|---|---|---|
| `issue_comment` | anyone (fork, read-only) | nothing: commands need write access | write-access check (built in) |
| `issue_comment` by a maintainer on an untrusted PR | fork, read-only | the PR's Terraform code; its `nikama.yml` unless `config-ref` | `config-ref`, `allow-run-steps`, `allowed-providers` |
| `pull_request` | fork | nothing useful: read-only token, no OIDC token, no secrets | GitHub |
| `pull_request` | write access, same repository | the PR's workflow file, so everything | not solvable in nikama: trust write access, or drop `on.pull_request` and use comment commands with branch protection, or gate the cloud role on a protected GitHub Environment |

With comment-only triggering, `config-ref: default` and `allowed-providers`
hold against users with write access too: changing either requires a merge
to the default branch.

### Release asset verification

The binary itself is checked before it runs: the action verifies the
downloaded release against the release's `SHA256SUMS` and against the build
provenance attestation GitHub signed for the release workflow, so an asset
replaced after publication is refused. The attestation check uses the
runner's `gh` and can be skipped with `verify-attestation: false` (the
`SHA256SUMS` check always runs). To check a release by hand:

```sh
gh attestation verify nikama-linux-x86_64.tar.gz --repo kangaechu/tf-nikama
```

## Running the binary directly

### Environment variables

The action turns every input into an environment variable for the binary;
set the same variables when running it directly. Where a `NIKAMA_*` name and
a Digger-compatible name both exist, `NIKAMA_*` wins. The main ones are
below; see
[PARAMETERS.md](PARAMETERS.md#binary-flags-and-environment-variables) for
the full list.

| Variable | Purpose |
|---|---|
| `GITHUB_TOKEN`, `GITHUB_CONTEXT`, `GITHUB_REPOSITORY` | required for PR mode |
| `NIKAMA_MODE` | `` / `manual` / `drift-detection` |
| `NIKAMA_COMMAND`, `NIKAMA_PROJECT` | manual mode |
| `LOCK_PROVIDER`, `NIKAMA_LOCK_TABLE`, `AWS_S3_LOCK_BUCKET`, `GOOGLE_STORAGE_LOCK_BUCKET` | PR locks |
| `PLAN_UPLOAD_DESTINATION`, `AWS_S3_BUCKET`, `GOOGLE_STORAGE_PLAN_ARTEFACT_BUCKET` | plan storage |
| `NIKAMA_CONFIG_REF`, `NIKAMA_ALLOW_RUN_STEPS`, `NIKAMA_ALLOWED_PROVIDERS` | trusted configuration and provider allowlist |

### Validating locally

`--validate` loads and validates the configuration, prints the projects
(including those generated by `generate_projects`) and exits. `--local`
skips the GitHub Actions detection:

```sh
nikama --validate --local
```

Manual mode runs locally too: set `NIKAMA_MODE=manual`, `NIKAMA_COMMAND` and
`NIKAMA_PROJECT`, provide cloud credentials and run `nikama --local`.

### Exit codes

| Code | Meaning |
|---|---|
| `0` | ok, or nothing to do (unhandled event, no impacted project, comment from a user without write access) |
| `1` | configuration error (loading or validating `nikama.yml` failed, manual-mode input missing) |
| `2` | lock provider initialisation error |
| `3` | GitHub context parse error |
| `4` | initialisation error |
| `6` | event error |
| `7` | command error (manual mode with a command other than `plan` / `apply` / `destroy`) |
| `8` | at least one job failed (a failed apply; in drift mode also a missing notification target or a failed notification) |
| `10` | not running in GitHub Actions (and no `--local`) |

Events the action does not handle (for example `push` or `workflow_run`
reaching the PR mode) are ignored with exit `0`.
