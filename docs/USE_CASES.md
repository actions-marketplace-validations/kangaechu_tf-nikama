# Use cases

[日本語版](USE_CASES.ja.md)

Settings looked up by what you want to achieve. Each entry has the goal, the
workflow and `nikama.yml` snippets, and a link to the section of
[CONFIGURATION.md](CONFIGURATION.md) that explains how it works. Every key
and input is listed in [PARAMETERS.md](PARAMETERS.md).

**Day to day**

- [Plan on pull requests and apply from a comment](#plan-on-pull-requests-and-apply-from-a-comment)
- [Require a review before apply](#require-a-review-before-apply)
- [Merge automatically after a successful apply](#merge-automatically-after-a-successful-apply)
- [Detect drift on a schedule and get notified](#detect-drift-on-a-schedule-and-get-notified)
  - [Cache Terraform providers](#cache-terraform-providers)
- [Run plan / apply / destroy by hand](#run-plan--apply--destroy-by-hand)
- [Use `-target` / `-replace` from a comment](#use--target---replace-from-a-comment)

**Repository layout**

- [Apply several projects in dependency order](#apply-several-projects-in-dependency-order)
- [Turn directories into projects automatically](#turn-directories-into-projects-automatically)
- [Staging and production from one directory](#staging-and-production-from-one-directory)
- [Plan dependants when a local module changes](#plan-dependants-when-a-local-module-changes)
- [Use var-files and extra steps](#use-var-files-and-extra-steps)
- [Hide secrets from the output](#hide-secrets-from-the-output)
- [Use OpenTofu](#use-opentofu)

**Locks and working in parallel**

- [Keep Renovate / Dependabot pull requests from blocking anyone](#keep-renovate--dependabot-pull-requests-from-blocking-anyone)
- [Keep plans from blocking other pull requests](#keep-plans-from-blocking-other-pull-requests)

**Cloud and credentials**

- [Run on AWS without DynamoDB](#run-on-aws-without-dynamodb)
- [Run on Google Cloud](#run-on-google-cloud)
- [Use a different IAM role per project](#use-a-different-iam-role-per-project)

**Security and appearance**

- [Plan untrusted pull requests safely](#plan-untrusted-pull-requests-safely)
- [Change how comments look](#change-how-comments-look)
- [Check the configuration locally](#check-the-configuration-locally)

## Plan on pull requests and apply from a comment

The basic setup. Use the workflow from the
[README quick start](../README.md#quick-start) as it is and list the projects
in `nikama.yml`.

```yaml
projects:
  - name: network
    dir: infra/network
  - name: app
    dir: infra/app
    depends_on: [network]
```

1. Open a pull request or push to it: the projects touched by the changed
   files are planned and the result appears in one comment.
2. Comment `nikama apply`: the stored plans are applied in dependency order.
   `nikama apply -p app` narrows it to one project.
3. Merge: the locks the PR held are released.

How it works: [How a run works](CONFIGURATION.md#how-a-run-works),
[Comment commands](CONFIGURATION.md#comment-commands),
[PR locks](CONFIGURATION.md#pr-locks)

## Require a review before apply

Add `approved` to `apply_requirements` and apply is refused until a user with
write access other than the author has approved the PR. When branch
protection already requires reviews, the default `mergeable` has the same
effect.

```yaml
projects:
  - name: app
    dir: infra/app
    apply_requirements: [approved, mergeable]
```

To keep a PR from being merged before it is applied, add `digger/apply` to
the required status checks of branch protection. Do not require the nikama
workflow job itself: that breaks auto-merge.

How it works: [Apply requirements](CONFIGURATION.md#apply-requirements),
[Commit statuses](CONFIGURATION.md#commit-statuses)

## Merge automatically after a successful apply

```yaml
auto_merge: true
auto_merge_strategy: squash   # or merge / rebase
```

When the base branch restricts who can push, the default `GITHUB_TOKEN`
cannot merge. Create a GitHub App, put it on the allow list and run with its
token. The app needs **Contents**, **Pull requests** and **Commit statuses**
read and write (and **Issues** if drift detection reports to issues).

```yaml
    steps:
      - uses: actions/create-github-app-token@v3
        id: app-token
        with:
          app-id: ${{ secrets.NIKAMA_APP_ID }}
          private-key: ${{ secrets.NIKAMA_APP_PRIVATE_KEY }}
      - uses: actions/checkout@v7
        # ...
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          github-token: ${{ steps.app-token.outputs.token }}
          # ...
```

A merge made with an app token also triggers `push` workflows on the base
branch, so a workflow that applies after merge keeps working.

How it works:
[Auto-merge and branch protection](CONFIGURATION.md#auto-merge-and-branch-protection)

## Detect drift on a schedule and get notified

Set `mode: drift-detection` in a `schedule` workflow. The target is either a
Slack incoming webhook or GitHub issues.

```yaml
name: drift
on:
  schedule:
    - cron: "0 0 * * *"

permissions:
  contents: read
  issues: write      # with drift-github-issues: true
  id-token: write

jobs:
  drift:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      # ... the Terraform and cloud credential steps from the quick start ...
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          mode: drift-detection
          drift-detection-slack-notification-url: ${{ secrets.SLACK_WEBHOOK }}
          drift-slack-notification-prefix: "<@U012AB3CD> please check the drift"
```

For issues, replace the two Slack lines with the following. One issue is
created per drifted project and updated on later runs.

```yaml
          drift-github-issues: "true"
          drift-github-issue-label: terraform-drift
```

Exclude a project with `drift_detection: false`; `drift_include_patterns` /
`drift_exclude_patterns` filter by directory.

```yaml
projects:
  - name: sandbox
    dir: infra/sandbox
    drift_detection: false
```

How it works: [Drift detection](CONFIGURATION.md#drift-detection)

### Cache Terraform providers

When several projects use the same provider version, a shared cache cuts down
on repeated downloads. Use `actions/cache` to save the provider directory and
reuse it on later runs.

Add the two cache steps after checkout and Terraform setup, before nikama.
Set `TF_PLUGIN_CACHE_DIR` in the existing nikama step's `env`.

```yaml
- name: Cache Terraform providers
  uses: actions/cache@v6.1.0
  with:
    path: ${{ runner.temp }}/terraform-provider-cache
    key: terraform-drift-providers-${{ runner.os }}-${{ runner.arch }}-${{ hashFiles('.terraform-version', '**/.terraform.lock.hcl') }}

- name: Create Terraform provider cache directory
  run: mkdir -p "$RUNNER_TEMP/terraform-provider-cache"

- uses: kangaechu/tf-nikama@v0.13.0
  with:
    mode: drift-detection
    # Keep your existing notification settings here
  env:
    TF_PLUGIN_CACHE_DIR: ${{ runner.temp }}/terraform-provider-cache
```

Commit `.terraform-version` and each project's `.terraform.lock.hcl` for this
example. If you manage the Terraform version elsewhere, include that version
in the cache key. Nikama runs `init` one at a time to avoid concurrent writes
to the cache. `plan` can still run in parallel.

## Run plan / apply / destroy by hand

Set `mode: manual` in a `workflow_dispatch` workflow. `destroy` is only
available this way.

```yaml
name: nikama-manual
on:
  workflow_dispatch:
    inputs:
      project:
        description: project name from nikama.yml
        required: true
      command:
        description: nikama plan / nikama apply / nikama destroy
        default: nikama plan

permissions:
  contents: read
  id-token: write

jobs:
  nikama:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      # ... the Terraform and cloud credential steps from the quick start ...
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          mode: manual
          command: ${{ inputs.command }}
          project: ${{ inputs.project }}
```

There is no pull request, so locks, plan storage, apply requirements and PR
comments are not used; the result goes to the job log. To keep `destroy` from
being run by anyone, consider binding the workflow to a protected GitHub
Environment.

How it works: [Manual runs](CONFIGURATION.md#manual-runs)

## Use `-target` / `-replace` from a comment

Once `nikama.yml` lists the arguments that may be passed, everything after
`--` on a comment goes to `terraform plan`.

```yaml
allowed_plan_args:
  - "-target=*"
  - "-replace=*"
  - "-refresh=false"
```

```
nikama plan -p app -- -target=module.vpc
nikama plan -p app -- -replace=aws_instance.web
```

With plan storage, `nikama apply -p app` applies the stored plan, targeting
included. Without plan storage, pass the same arguments again:
`nikama apply -p app -- -target=module.vpc`.

How it works:
[Extra arguments on comments](CONFIGURATION.md#extra-arguments-on-comments)

## Apply several projects in dependency order

List the projects that must be applied first in `depends_on`. When a
dependency changes, the projects that depend on it are planned too.

```yaml
projects:
  - name: network
    dir: infra/network
  - name: db
    dir: infra/db
    depends_on: [network]
  - name: app
    dir: infra/app
    depends_on: [network, db]

dependency_configuration:
  mode: hard                   # soft: dependencies only order applies
  on_failure: skip_dependents  # abort / continue
concurrency:
  max_parallel: 4              # parallel plans
  apply_parallelism: 1         # parallel applies within one level
```

How it works: [Dependencies](CONFIGURATION.md#dependencies)

## Turn directories into projects automatically

`generate_projects` registers every directory containing `*.tf` / `*.tofu`
files as a project. `modules` directories are skipped.

```yaml
generate_projects:
  blocks:
    - block_name: services
      include: "services/**"
      exclude: "services/_shared/**"
    - block_name: platform
      include: "platform/**"
      workflow: with_vars
```

Generated projects are named after the directory with `/` replaced by `_`
(`services/api` → `services_api`). Projects that need `depends_on` or
`branch` go into `projects` by hand; the two can be combined.

How it works: [Generating projects](CONFIGURATION.md#generating-projects)

## Staging and production from one directory

Register the same `dir` twice with different workspaces and bind each to a
base branch with `branch`. PRs into `develop` plan only staging; PRs into
`main` plan only production.

```yaml
projects:
  - name: app-staging
    dir: infra/app
    workspace: staging
    branch: ^develop$
  - name: app-prod
    dir: infra/app
    workspace: prod
    branch: ^main$
    apply_requirements: [approved, mergeable]
```

How it works: [Base branch filter](CONFIGURATION.md#base-branch-filter)

## Plan dependants when a local module changes

```yaml
autoplan_modules: true
```

The `source` of every `module` block starting with `./` or `../` is followed,
so a change under a referenced directory plans the project as well.

How it works: [Local modules](CONFIGURATION.md#local-modules)

## Use var-files and extra steps

Define a workflow and select it from the project. What a `run:` step writes
to `$NIKAMA_OUT` shows up in the PR comment.

```yaml
projects:
  - name: app
    dir: infra/app
    workflow: with_vars

workflows:
  with_vars:
    env_vars:
      commands:
        - name: TF_VAR_api_key
          value_from: API_KEY        # taken from the job's environment
    plan:
      steps:
        - init
        - plan:
            extra_args: ["-var-file=env.tfvars"]
        - run: "echo \"planned $PROJECT_NAME from $PR_BRANCH\" >> $NIKAMA_OUT"
    apply:
      steps:
        - init
        - apply
```

How it works: [Customising workflows](CONFIGURATION.md#customising-workflows)

## Hide secrets from the output

Matches of a stage's `filter_regex` are replaced with `<REDACTED>` in the log
and in the PR comment.

```yaml
workflows:
  default:
    plan:
      filter_regex: '(password|secret)\s*=\s*"[^"]*"'
      steps: [init, plan]
    apply:
      filter_regex: '(password|secret)\s*=\s*"[^"]*"'
      steps: [init, apply]
```

How it works:
[Environment variables and redaction](CONFIGURATION.md#environment-variables-and-redaction)

## Use OpenTofu

Install `tofu` on the runner and set `opentofu: true` on the project.

```yaml
      - uses: opentofu/setup-opentofu@v1
        with:
          tofu_wrapper: false
```

```yaml
projects:
  - name: app
    dir: infra/app
    opentofu: true
```

How it works: [OpenTofu](CONFIGURATION.md#opentofu)

## Keep Renovate / Dependabot pull requests from blocking anyone

Name the label your dependency-update PRs carry in `no_lock_label` and those
PRs plan without taking locks, so a version bump across every directory never
blocks another PR's apply.

```yaml
no_lock_label: dependencies
```

For Renovate set `"labels": ["dependencies"]` in `renovate.json`; for
Dependabot use `labels:` in `dependabot.yml`. Without a label, commenting
`nikama plan --no-lock` does the same.

How it works: [PR locks](CONFIGURATION.md#pr-locks)

## Keep plans from blocking other pull requests

By default the first plan takes the lock and the PR holds it until it is
closed. To lock only on apply, set `pr_locks: on_apply` and add `undiverged`
so a stale plan cannot be applied.

```yaml
pr_locks: on_apply

projects:
  - name: app
    dir: infra/app
    apply_requirements: [mergeable, undiverged]
```

How it works: [PR locks](CONFIGURATION.md#pr-locks)

## Run on AWS without DynamoDB

With `lock-provider: s3`, locks and plan files both live in S3. The role only
needs `s3:PutObject`, `s3:GetObject`, `s3:DeleteObject` and `s3:ListBucket`
on the bucket.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: s3
          aws-lock-bucket: my-plan-bucket
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

How it works:
[Lock and plan storage providers](CONFIGURATION.md#lock-and-plan-storage-providers)

## Run on Google Cloud

Replace the AWS credentials step with `google-github-actions/auth` and keep
locks and plans in Cloud Storage buckets. The service account needs
`roles/storage.objectUser` on both buckets.

```yaml
      - uses: google-github-actions/auth@v3
        with:
          workload_identity_provider: projects/123456789012/locations/global/workloadIdentityPools/github/providers/github
          service_account: nikama@my-project.iam.gserviceaccount.com
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: gcp
          google-lock-bucket: my-lock-bucket
          upload-plan-destination: gcp
          upload-plan-destination-gcp-bucket: my-plan-bucket
```

How it works:
[Lock and plan storage providers](CONFIGURATION.md#lock-and-plan-storage-providers)

## Use a different IAM role per project

The workflow's credentials serve locks and plan storage; Terraform runs with
the project's own role. The role is assumed with the GitHub OIDC token, so
the workflow needs `id-token: write`.

```yaml
projects:
  - name: app-prod
    dir: infra/app
    workspace: prod
    aws_role_to_assume:
      aws_role_region: ap-northeast-1
      state: arn:aws:iam::123456789012:role/tf-state     # init (state backend)
      command: arn:aws:iam::123456789012:role/tf-apply   # plan / apply
```

Blocks of `generate_projects` take the same key. The plan and apply stages
must start with `init` (the built-in workflow does).

How it works: [AWS credentials](CONFIGURATION.md#aws-credentials)

## Plan untrusted pull requests safely

To keep a PR's `nikama.yml`, `run:` steps and providers from running with
the job's credentials, read the configuration from the default branch and
restrict providers to an allowlist.

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          config-ref: default
          allow-run-steps: "false"
          allowed-providers: "hashicorp/aws, hashicorp/random"
```

Comment commands are only accepted from users with write access, so a PR
from a fork is planned only when a maintainer comments `nikama plan`.
Changes to `nikama.yml` take effect once merged.

How it works: [Security](CONFIGURATION.md#security),
[What protects against whom](CONFIGURATION.md#what-protects-against-whom)

## Change how comments look

```yaml
comment:
  mode: single            # per_project: one per project / latest: one, overwritten
  show_empty_plans: hide  # drop projects without changes from the table
timezone: Asia/Tokyo      # show the start time in JST
wakeup_word: tf           # react to `tf plan` / `tf apply`
```

How it works: [PR comments](CONFIGURATION.md#pr-comments),
[Wakeup word](CONFIGURATION.md#wakeup-word)

## Check the configuration locally

Run the release `nikama` binary at the repository root to validate
`nikama.yml` and print the projects, including the ones `generate_projects`
produces.

```sh
nikama --validate --local
```

How it works:
[Running the binary directly](CONFIGURATION.md#running-the-binary-directly)
