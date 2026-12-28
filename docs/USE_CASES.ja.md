# ユースケース別ガイド

[English](USE_CASES.md)

「やりたいこと」から設定を引くための一覧です。各項目は目的、ワークフローと
`nikama.yml` の断片、仕組みを説明している
[CONFIGURATION.ja.md](CONFIGURATION.ja.md) の節へのリンクで構成します。
キーと入力の一覧は [PARAMETERS.ja.md](PARAMETERS.ja.md) を参照してください。

**日々の運用**

- [プルリクエストで plan し、コメントで apply する](#プルリクエストで-plan-しコメントで-apply-する)
- [apply の前にレビュー承認を必須にする](#apply-の前にレビュー承認を必須にする)
- [apply が成功したら自動でマージする](#apply-が成功したら自動でマージする)
- [ドリフトを定期的に検知して通知する](#ドリフトを定期的に検知して通知する)
  - [Terraform プロバイダをキャッシュする](#terraform-プロバイダをキャッシュする)
- [手動で plan / apply / destroy する](#手動で-plan--apply--destroy-する)
- [コメントから `-target` / `-replace` を使う](#コメントから--target---replace-を使う)

**リポジトリの構成**

- [複数のプロジェクトを依存関係の順に apply する](#複数のプロジェクトを依存関係の順に-apply-する)
- [ディレクトリを自動でプロジェクトにする](#ディレクトリを自動でプロジェクトにする)
- [1 つのディレクトリで staging / production を分ける](#1-つのディレクトリで-staging--production-を分ける)
- [ローカルモジュールの変更で利用側も plan する](#ローカルモジュールの変更で利用側も-plan-する)
- [var-file や追加のステップを使う](#var-file-や追加のステップを使う)
- [出力から秘密情報を隠す](#出力から秘密情報を隠す)
- [OpenTofu を使う](#opentofu-を使う)

**ロックと同時作業**

- [Renovate / Dependabot の PR に誰もブロックされないようにする](#renovate--dependabot-の-pr-に誰もブロックされないようにする)
- [plan が他の PR をブロックしないようにする](#plan-が他の-pr-をブロックしないようにする)

**クラウドと認証**

- [DynamoDB を使わずに AWS で運用する](#dynamodb-を使わずに-aws-で運用する)
- [Google Cloud で運用する](#google-cloud-で運用する)
- [プロジェクトごとに別の IAM ロールを使う](#プロジェクトごとに別の-iam-ロールを使う)

**セキュリティと見た目**

- [外部コントリビュータの PR を安全に plan する](#外部コントリビュータの-pr-を安全に-plan-する)
- [コメントの出し方を変える](#コメントの出し方を変える)
- [設定をローカルで確認する](#設定をローカルで確認する)

## プルリクエストで plan し、コメントで apply する

基本の使い方です。ワークフローは [README のクイックスタート](../README.ja.md#クイックスタート)
をそのまま使い、`nikama.yml` にプロジェクトを列挙します。

```yaml
projects:
  - name: network
    dir: infra/network
  - name: app
    dir: infra/app
    depends_on: [network]
```

1. プルリクエストを開く、または push すると、変更ファイルに関係するプロジェクトが
   plan され、結果が 1 件のコメントに表示されます。
2. `nikama apply` とコメントすると、保存された plan が依存関係の順に apply されます。
   `nikama apply -p app` で 1 つに絞れます。
3. マージすると PR が持っていたロックが解放されます。

仕組み: [実行の流れ](CONFIGURATION.ja.md#実行の流れ)、
[コメントコマンド](CONFIGURATION.ja.md#コメントコマンド)、
[PR ロック](CONFIGURATION.ja.md#pr-ロック)

## apply の前にレビュー承認を必須にする

`apply_requirements` に `approved` を加えると、作者以外の書き込み権限を持つ
ユーザーの承認がない PR では apply が拒否されます。ブランチ保護でレビューを
必須にしている場合は、デフォルトの `mergeable` だけでも同じ効果があります。

```yaml
projects:
  - name: app
    dir: infra/app
    apply_requirements: [approved, mergeable]
```

apply 前のマージを防ぐには、ブランチ保護の必須ステータスチェックに
`digger/apply` を追加してください。nikama のワークフロージョブ自体を必須にすると
自動マージが動かなくなります。

仕組み: [apply の条件](CONFIGURATION.ja.md#apply-の条件)、
[コミットステータス](CONFIGURATION.ja.md#コミットステータス)

## apply が成功したら自動でマージする

```yaml
auto_merge: true
auto_merge_strategy: squash   # merge / rebase も可
```

ベースブランチで push できる人を制限している場合、デフォルトの `GITHUB_TOKEN`
ではマージできません。許可リストに追加できる GitHub App を作り、そのトークンで
実行します。App に必要な権限は **Contents**、**Pull requests**、**Commit
statuses** の read and write（ドリフト検知を Issue に出すなら **Issues** も）です。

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

App トークンによるマージはベースブランチの `push` ワークフローもトリガーするので、
マージ後に apply するワークフローも動きます。

仕組み: [自動マージとブランチ保護](CONFIGURATION.ja.md#自動マージとブランチ保護)

## ドリフトを定期的に検知して通知する

`schedule` のワークフローで `mode: drift-detection` を指定します。通知先は Slack の
incoming webhook か GitHub Issue のどちらかです。

```yaml
name: drift
on:
  schedule:
    - cron: "0 0 * * *"

permissions:
  contents: read
  issues: write      # drift-github-issues: true のとき
  id-token: write

jobs:
  drift:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      # ... Terraform とクラウド認証のステップはクイックスタートと同じ ...
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          mode: drift-detection
          drift-detection-slack-notification-url: ${{ secrets.SLACK_WEBHOOK }}
          drift-slack-notification-prefix: "<@U012AB3CD> ドリフトを確認してください"
```

Issue にする場合は Slack の 2 行の代わりに次を指定します。ドリフトしたプロジェクト
ごとに 1 件の Issue が作られ、次回以降は同じ Issue が更新されます。

```yaml
          drift-github-issues: "true"
          drift-github-issue-label: terraform-drift
```

対象から外したいプロジェクトには `drift_detection: false` を書きます。
`drift_include_patterns` / `drift_exclude_patterns` でディレクトリ単位でも絞れます。

```yaml
projects:
  - name: sandbox
    dir: infra/sandbox
    drift_detection: false
```

仕組み: [ドリフト検知](CONFIGURATION.ja.md#ドリフト検知)

### Terraform プロバイダをキャッシュする

複数のプロジェクトが同じバージョンのプロバイダを使う場合は、キャッシュを共有すると
ダウンロードの重複を減らせます。`actions/cache` でプロバイダ用のディレクトリを保存すると、
次の実行でも再利用できます。

チェックアウトと Terraform のセットアップの後、nikama の前にキャッシュの 2 ステップを
追加します。既存の nikama ステップの `env` に `TF_PLUGIN_CACHE_DIR` を設定してください。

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
    # 既存の通知設定をここに残す
  env:
    TF_PLUGIN_CACHE_DIR: ${{ runner.temp }}/terraform-provider-cache
```

この例では `.terraform-version` と各プロジェクトの `.terraform.lock.hcl` をコミットして
おきます。Terraform のバージョンを別の場所で管理している場合は、その値をキャッシュキーに
含めてください。nikama はキャッシュへの同時書き込みを避けるために `init` を 1 つずつ
実行します。`plan` は並列で実行できます。

## 手動で plan / apply / destroy する

`workflow_dispatch` のワークフローで `mode: manual` を指定します。`destroy` は
このモードでしか実行できません。

```yaml
name: nikama-manual
on:
  workflow_dispatch:
    inputs:
      project:
        description: nikama.yml のプロジェクト名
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
      # ... Terraform とクラウド認証のステップはクイックスタートと同じ ...
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          mode: manual
          command: ${{ inputs.command }}
          project: ${{ inputs.project }}
```

プルリクエストがないため、ロック、plan 保存、apply の条件、PR コメントは使われず、
結果はジョブログに出ます。`destroy` を誰でも実行できないように、ワークフローを
保護された GitHub Environment に紐づけることを検討してください。

仕組み: [手動実行](CONFIGURATION.ja.md#手動実行)

## コメントから `-target` / `-replace` を使う

渡してよい引数を `nikama.yml` で許可すると、コメントの `--` 以降が
`terraform plan` に渡ります。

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

plan 保存を使っている場合、`nikama apply -p app` は保存された plan（ターゲット指定を
含む）をそのまま apply します。plan 保存がない場合は `nikama apply -p app -- -target=module.vpc`
のように同じ引数を渡してください。

仕組み: [コメントでの追加引数](CONFIGURATION.ja.md#コメントでの追加引数)

## 複数のプロジェクトを依存関係の順に apply する

`depends_on` に先に apply すべきプロジェクトを書きます。依存先が変更されると、
依存するプロジェクトも plan されます。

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
  mode: hard                   # soft: 依存関係は apply の順序にだけ使う
  on_failure: skip_dependents  # abort / continue
concurrency:
  max_parallel: 4              # plan の並列数
  apply_parallelism: 1         # 同じレベル内の apply の並列数
```

仕組み: [依存関係](CONFIGURATION.ja.md#依存関係)

## ディレクトリを自動でプロジェクトにする

`generate_projects` は `*.tf` / `*.tofu` を含むディレクトリをプロジェクトとして
登録します。`modules` ディレクトリは対象外です。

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

生成されるプロジェクト名は `services/api` → `services_api` のように、`/` を `_` に
置き換えたものです。`depends_on` や `branch` が必要なプロジェクトは `projects` に
手で書き、両者を併用してください。

仕組み: [プロジェクトの自動検出](CONFIGURATION.ja.md#プロジェクトの自動検出)

## 1 つのディレクトリで staging / production を分ける

同じ `dir` をワークスペース違いで 2 回登録し、`branch` でベースブランチに
結びつけます。`develop` 向けの PR は staging だけ、`main` 向けの PR は production
だけを plan します。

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

仕組み: [ベースブランチフィルタ](CONFIGURATION.ja.md#ベースブランチフィルタ)

## ローカルモジュールの変更で利用側も plan する

```yaml
autoplan_modules: true
```

各プロジェクトの `module` ブロックの `source`（`./` または `../` で始まるもの）を
たどり、参照先のディレクトリの変更でもプロジェクトが plan されます。

仕組み: [ローカルモジュール](CONFIGURATION.ja.md#ローカルモジュール)

## var-file や追加のステップを使う

ワークフローを定義してプロジェクトから選びます。`run:` ステップの出力を
`$NIKAMA_OUT` に書くと PR コメントに表示されます。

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
          value_from: API_KEY        # ジョブの環境変数から取る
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

仕組み: [ワークフローのカスタマイズ](CONFIGURATION.ja.md#ワークフローのカスタマイズ)

## 出力から秘密情報を隠す

ステージの `filter_regex` に一致した箇所は、ログと PR コメントで `<REDACTED>` に
置き換えられます。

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

仕組み: [環境変数と秘匿](CONFIGURATION.ja.md#環境変数と秘匿)

## OpenTofu を使う

ランナーに `tofu` を入れ、プロジェクトで `opentofu: true` を指定します。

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

仕組み: [OpenTofu](CONFIGURATION.ja.md#opentofu)

## Renovate / Dependabot の PR に誰もブロックされないようにする

依存更新の PR が付けるラベルを `no_lock_label` に指定すると、その PR はロックを
取らずに plan します。全ディレクトリにまたがるバージョン更新でも、他の PR の
apply を止めません。

```yaml
no_lock_label: dependencies
```

Renovate なら `renovate.json` の `"labels": ["dependencies"]`、Dependabot なら
`dependabot.yml` の `labels:` で同じラベルを付けます。ラベルを使わない場合は
コメントで `nikama plan --no-lock` としても同じです。

仕組み: [PR ロック](CONFIGURATION.ja.md#pr-ロック)

## plan が他の PR をブロックしないようにする

デフォルトでは最初の plan でロックを取り、PR がクローズされるまで保持します。
apply のときだけロックしたい場合は `pr_locks: on_apply` にし、古い plan を apply
しないよう `undiverged` を加えます。

```yaml
pr_locks: on_apply

projects:
  - name: app
    dir: infra/app
    apply_requirements: [mergeable, undiverged]
```

仕組み: [PR ロック](CONFIGURATION.ja.md#pr-ロック)

## DynamoDB を使わずに AWS で運用する

`lock-provider: s3` にすると、ロックも plan ファイルも S3 だけで持てます。
ロールに必要なのはバケットへの `s3:PutObject`、`s3:GetObject`、`s3:DeleteObject`、
`s3:ListBucket` だけです。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: s3
          aws-lock-bucket: my-plan-bucket
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

仕組み: [ロックと plan 保存のプロバイダ](CONFIGURATION.ja.md#ロックと-plan-保存のプロバイダ)

## Google Cloud で運用する

AWS の認証ステップを `google-github-actions/auth` に置き換え、ロックと plan を
Cloud Storage のバケットに置きます。サービスアカウントには両方のバケットに対する
`roles/storage.objectUser` が必要です。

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

仕組み: [ロックと plan 保存のプロバイダ](CONFIGURATION.ja.md#ロックと-plan-保存のプロバイダ)

## プロジェクトごとに別の IAM ロールを使う

ワークフローの認証情報はロックと plan 保存に使い、Terraform はプロジェクトごとの
ロールで実行します。GitHub の OIDC トークンでロールを引き受けるため、ワークフローに
`id-token: write` が必要です。

```yaml
projects:
  - name: app-prod
    dir: infra/app
    workspace: prod
    aws_role_to_assume:
      aws_role_region: ap-northeast-1
      state: arn:aws:iam::123456789012:role/tf-state     # init（state バックエンド）用
      command: arn:aws:iam::123456789012:role/tf-apply   # plan / apply 用
```

`generate_projects` のブロックにも同じキーを書けます。plan と apply のステージは
`init` で始める必要があります（組み込みのワークフローはそうなっています）。

仕組み: [AWS 認証](CONFIGURATION.ja.md#aws-認証)

## 外部コントリビュータの PR を安全に plan する

PR が持ち込む `nikama.yml`、`run:` ステップ、プロバイダをジョブの認証情報で
実行させないために、設定をデフォルトブランチから読み、プロバイダを許可リストに
限定します。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          config-ref: default
          allow-run-steps: "false"
          allowed-providers: "hashicorp/aws, hashicorp/random"
```

コメントコマンドは書き込み権限のあるユーザーからしか受け付けないので、フォークからの
PR はメンテナが `nikama plan` とコメントしたときだけ plan されます。`nikama.yml` の
変更はマージ後に有効になります。

仕組み: [セキュリティ](CONFIGURATION.ja.md#セキュリティ)、
[誰から何を守るか](CONFIGURATION.ja.md#誰から何を守るか)

## コメントの出し方を変える

```yaml
comment:
  mode: single            # per_project: プロジェクトごと / latest: 1 件を上書き
  show_empty_plans: hide  # 変更のないプロジェクトを表から消す
timezone: Asia/Tokyo      # コメントの開始時刻を JST で表示
wakeup_word: tf           # `tf plan` / `tf apply` で反応させる
```

仕組み: [PR コメント](CONFIGURATION.ja.md#pr-コメント)、
[ウェイクアップワード](CONFIGURATION.ja.md#ウェイクアップワード)

## 設定をローカルで確認する

リリースの `nikama` バイナリをリポジトリルートで実行すると、`nikama.yml` を検証して
プロジェクト一覧（`generate_projects` の結果を含む）を表示します。

```sh
nikama --validate --local
```

仕組み: [バイナリを直接実行する](CONFIGURATION.ja.md#バイナリを直接実行する)
