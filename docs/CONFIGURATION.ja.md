# 設定ガイド

[English](CONFIGURATION.md)

nikama の機能と設定を解説します。
すべての入力・キー変数をデフォルト値つきで一覧にしたものは [PARAMETERS.ja.md](PARAMETERS.ja.md)、やりたいこと別の設定例は [USE_CASES.ja.md](USE_CASES.ja.md)、ワークフローの雛形は [README](../README.ja.md#クイックスタート) を参照してください。

- [実行モード](#実行モード)
- [実行の流れ](#実行の流れ)
- [コミットステータス](#コミットステータス)
- [プロジェクト](#プロジェクト)
  - [プロジェクトの自動検出](#プロジェクトの自動検出)
  - [依存関係](#依存関係)
  - [ベースブランチフィルタ](#ベースブランチフィルタ)
  - [ローカルモジュール](#ローカルモジュール)
  - [OpenTofu](#opentofu)
- [ワークフローのカスタマイズ](#ワークフローのカスタマイズ)
  - [ステップ](#ステップ)
  - [`run:` ステップ](#run-ステップ)
  - [環境変数と秘匿](#環境変数と秘匿)
  - [イベントごとのコマンド](#イベントごとのコマンド)
- [AWS 認証](#aws-認証)
- [コメントコマンド](#コメントコマンド)
  - [ウェイクアップワード](#ウェイクアップワード)
  - [コメントでの追加引数](#コメントでの追加引数)
  - [ドラフトのプルリクエスト](#ドラフトのプルリクエスト)
- [PR ロック](#pr-ロック)
- [ロックと plan 保存のプロバイダ](#ロックと-plan-保存のプロバイダ)
- [apply の条件](#apply-の条件)
- [自動マージとブランチ保護](#自動マージとブランチ保護)
- [PR コメント](#pr-コメント)
  - [コメントモード](#コメントモード)
  - [タイムゾーン](#タイムゾーン)
  - [古い plan コメントの折りたたみ](#古い-plan-コメントの折りたたみ)
- [手動実行](#手動実行)
- [ドリフト検知](#ドリフト検知)
  - [Slack](#slack)
  - [GitHub Issue](#github-issue)
- [セキュリティ](#セキュリティ)
  - [コマンドを実行できる人](#コマンドを実行できる人)
  - [設定の信頼](#設定の信頼)
  - [プロバイダの制限](#プロバイダの制限)
  - [誰から何を守るか](#誰から何を守るか)
  - [リリース資産の検証](#リリース資産の検証)
- [バイナリを直接実行する](#バイナリを直接実行する)
  - [環境変数](#環境変数)
  - [ローカルでの検証](#ローカルでの検証)
  - [終了コード](#終了コード)

## 実行モード

アクションの `mode` 入力で 3 つのモードを切り替えます。

| モード | トリガー | 何をするか |
|---|---|---|
| PR モード（`mode` が空、デフォルト） | `pull_request`、`issue_comment` | push で plan し、コメントで apply します。ロック、plan 保存、PR コメント、コミットステータスはこのモードのものです。 |
| 手動（`mode: manual`） | `workflow_dispatch` | 1 つのプロジェクトに対して plan / apply / destroy を実行します（「[手動実行](#手動実行)」参照）。 |
| ドリフト検知（`mode: drift-detection`） | `schedule` | すべてのプロジェクトを plan し、差分を Slack か GitHub Issue に通知します（「[ドリフト検知](#ドリフト検知)」参照）。 |

PR モードに `push` や `workflow_run` のような扱わないイベントが届いた場合は無視され、
終了コード `0` になります。以下、特に断りがない限り PR モードの説明です。

## 実行の流れ

1. イベントは各プロジェクトのワークフローの `workflow_configuration` コマンドに対応付けて実行します。
  （デフォルト: push → `nikama plan`、クローズ／マージ → `nikama unlock`。「[イベントごとのコマンド](#イベントごとのコマンド)」参照）。
   ドラフトのプルリクエストではデフォルトで何も実行されません。
2. PR の変更ファイルから影響を受けるプロジェクトを算出します
3. すべてのプロジェクトを *pending* とした実行コメントが即座に 1 件投稿され、コミットステータスも *pending* となります。
4. PR ロックを全プロジェクト分まとめて確認し、取得します（「[PR ロック](#pr-ロック)」参照）。
5. apply の前に、各プロジェクトの `apply_requirements` を PR に対して確認します（「[apply の条件](#apply-の条件)」参照）。
6. plan は並列に実行され（`concurrency.max_parallel`）、apply は依存関係の順にレベルごとに実行されます。プロジェクトが完了するたびにコメントが編集されます。
   apply は常に plan ファイルを使います。plan 保存が設定されている場合は保存されたplan を使い、保存された plan がなければ apply せずにジョブを失敗させます。
   plan 保存がない場合は apply の直前に plan を生成し、その要約をコメントに表示します。
   apply が失敗したときの残りの扱いは「[依存関係](#依存関係)」を参照してください。
7. コミットステータスが success / failure に設定されます（「[コミットステータス](#コミットステータス)」
   参照）。`auto_merge` はすべての apply が成功した場合に PR をマージします
   （「[自動マージとブランチ保護](#自動マージとブランチ保護)」参照）。

## コミットステータス

nikama は 2 つのコミットステータスを設定します。コンテキスト名は Digger と同じ`digger/plan` と `digger/apply` です。
実行開始時に *pending*、終了時に success / failure になります。

- 影響するプロジェクトがない push は `digger/plan` と `digger/apply` の両方を success にします。
- 変更のあるプロジェクトがない plan 実行も `digger/apply` を success にします。
  そのため、どちらも apply するものがない PR をブロックすることなく必須チェックとして使えます。
- どちらもコミット全体についての表明なので、影響を受けるプロジェクトの一部しか
  扱わない実行（`-p` / `-d`、または `--` 以降の引数で絞った plan）では success に
  なりません。一部だけの apply では `digger/apply` は pending のままです。
- 影響を受けるプロジェクトがあるのにそのイベントで何も実行されなかった場合は、
  どちらのコンテキストも success にはせず、現在の状態のまま残します。

ブランチ保護で必須にするのは、nikama のワークフロージョブではなく、これらのコミットステータスにしてください（理由は「[自動マージとブランチ保護](#自動マージとブランチ保護)」参照）。

## プロジェクト

プロジェクトは `dir` で指定した 1 つの Terraform / OpenTofu ルートモジュールと、`workspace`（デフォルト `default`）の組です。同じ `dir` を別のワークスペースで
複数回登録できます。`projects[]` のキーは
[PARAMETERS.ja.md](PARAMETERS.ja.md#projects) を参照してください。

### プロジェクトの自動検出

`generate_projects` は、`*.tf` または `*.tofu` ファイルを含むディレクトリを
プロジェクトとして自動登録します。`projects` と併用できます。

```yaml
generate_projects:
  blocks:
    - block_name: services
      include: "services/**"
      exclude: "services/_shared/**"
      workflow: default
```

- `modules` という名前のディレクトリと隠しディレクトリ（`.terraform` など）は
  走査しません。`traverse_to_nested_projects: false` にすると、プロジェクトとして
  検出したディレクトリの中はそれ以上探索しません。
- `include` / `exclude` はディレクトリに対する glob です（`dev/**` も
  `dev/**/*.tf` も動きます）。トップレベルの `include` / `exclude` と `blocks` は
  どちらか一方だけを使います。`include` のないブロックはエラー、トップレベルで
  `include` を省略すると何も生成されません。
- プロジェクト名はディレクトリの `/` を `_` に置き換えたものです（`dev/vpc` →
  `dev_vpc`、リポジトリルートは `root`）。
- 生成されたプロジェクトは `depends_on` と `branch` を持たず、
  `apply_requirements` は `[mergeable]` です。`workflow`、`workspace`、`opentofu`、
  `include_patterns` / `exclude_patterns`、AWS 認証、ドリフトのフィルタはブロック
  単位で指定します。
- `block_name` は、ドリフト検知の `block-filters` 入力で対象ブロックを選ぶために
  使います。
- 走査は常にチェックアウトに対して行われます。`config-ref` を設定していても、
  プルリクエストで追加されたディレクトリは検出されます。

### 依存関係

`depends_on` に先に apply すべきプロジェクトを列挙します。循環は設定エラーです。

```yaml
projects:
  - name: network
    dir: infra/network
  - name: app
    dir: infra/app
    depends_on: [network]
```

- **影響範囲**: `dependency_configuration.mode` が `hard`（デフォルト）のとき、
  プロジェクトが変更されると、それに直接または推移的に依存するプロジェクトも
  影響対象になり plan されます。`soft` では依存関係は apply の順序にだけ使われます。
- **apply の順序**: 依存関係をレベルに分け、レベルごとに apply します。同じレベルの
  プロジェクトは `concurrency.apply_parallelism`（デフォルト `1`）の数だけ並列に
  apply されます。plan は依存関係に関係なく `concurrency.max_parallel`
  （デフォルト `4`）で並列に実行されます。
- **失敗時**: `dependency_configuration.on_failure` で決まります。
  `skip_dependents`（デフォルト）は、失敗したプロジェクトに直接または推移的に
  依存するプロジェクトを、失敗したプロジェクト名とともに *skipped* と報告し、
  無関係なプロジェクトは後のレベルでも apply します。`abort` は以降のレベルを
  すべてスキップし（失敗したレベルで実行中の apply は完了まで走ります）、
  `continue` は依存するプロジェクトもそのまま apply します。すでに実行された
  apply がロールバックされることはありません。

```yaml
dependency_configuration:
  mode: hard
  on_failure: skip_dependents
concurrency:
  max_parallel: 4
  apply_parallelism: 1
```

### ベースブランチフィルタ

プロジェクトの `branch` は、プルリクエストのベースブランチ（PR のマージ先であり、
PR 自身のブランチではありません）に対して照合される正規表現です。`branch` が
一致しないプロジェクトは、そのプルリクエストの影響対象になりません。push 時の
plan は行われず、コメントの `-p` / `-d` でも選択されません（理由はコメントで
説明されます）。下流の `depends_on` プロジェクトも同じようにフィルタされます。
同じディレクトリを異なるワークスペースで 2 回登録できます:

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

照合はアンカーなしで行われるため、`main` が `maintenance` にも一致してはいけない
場合は `main` ではなく `^main$` と書いてください。手動実行とドリフト実行には
プルリクエストがないため、このフィルタは無視されます。

### ローカルモジュール

リポジトリ内の別の場所にあるモジュールを使うプロジェクトは、そのモジュールだけが
変更されても影響対象になりません（手動でそのディレクトリを `include_patterns` に
列挙している場合を除く）。`autoplan_modules: true` はこれを自動化します。各
プロジェクトディレクトリの `*.tf` / `*.tofu` ファイルを走査して、`source` が
ローカルパス（`./...` または `../...`）の `module` ブロックを探し、参照先の
ディレクトリを推移的にたどり、その配下のどこかの変更がプロジェクトに影響します。

```yaml
autoplan_modules: true
```

認識されるのは文字列リテラルのソースだけです。レジストリ、git、HTTP のソース、
`*.tf.json` ファイル、チェックアウトに存在しないディレクトリは無視されます。
走査はチェックアウトを読むため、`config-ref` を使っていてもプルリクエスト自身の
モジュール参照をたどりますが、これは影響対象のプロジェクトを広げることしか
できません。`generate_projects` は `modules` ディレクトリをプロジェクトにしない
ため、両者は併用できます。

### OpenTofu

プロジェクトの `opentofu: true` で、`terraform` の代わりに `tofu` を実行します。
`generate_projects` のブロックにも同じキーがあります。ランナーに `tofu` を
インストールしておいてください（たとえば `opentofu/setup-opentofu`）。それ以外の
挙動（plan ファイル、ロック、`allowed-providers`、`*.tofu` ファイルの検出）は
Terraform と同じです。

```yaml
projects:
  - name: app
    dir: infra/app
    opentofu: true
```

## ワークフローのカスタマイズ

`workflows.<name>` で plan / apply の各ステージで実行するステップと環境変数を
定義し、プロジェクトの `workflow` で選びます。`default` ワークフローは常に存在し、
`null` にすると組み込みのステップ（plan = `init`、`plan`、apply = `init`、`apply`）
を使います。キーの一覧は [PARAMETERS.ja.md](PARAMETERS.ja.md#workflowsname) を
参照してください。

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

### ステップ

ステップは `init`、`plan`、`apply`、`run` の 4 種類で、名前だけ、または
`extra_args` 付きで書きます。`extra_args` はそのコマンドにそのまま渡されます。

- plan ステージには `plan` ステップが必要です。plan ファイルが作られなかった場合、
  プロジェクトは失敗します。plan ステージの `apply` ステップは警告付きで無視
  されます。
- apply ステージは plan ファイルを apply します。plan 保存がない場合は、apply の
  直前に plan ステージを実行して plan ファイルを作ります。
- `destroy`（手動実行のみ）はステージを持たず、apply ステージの先頭が `init` なら
  その `extra_args` で `init` を実行し、続けて `destroy` を実行します。
- `TF_PLUGIN_CACHE_DIR` が設定されていると、プラグインキャッシュの競合を避けるため
  `init` ステップは 1 つずつ実行されます。
- プロジェクトの `workspace` が `default` 以外のとき、`init` の後にワークスペースを
  選択（なければ作成）します。

### `run:` ステップ

`run:` は任意のシェルコマンドをプロジェクトのディレクトリで実行します。デフォルトの
シェルは `bash -eo pipefail` で、`shell:` で変えられます。コマンドが 0 以外で終了
するとプロジェクトは失敗します。

`$NIKAMA_OUT` が指すファイルに書いた内容は、PR コメントのそのプロジェクトの行に
「additional output」として追記されます。`$NIKAMA_PLANFILE`（plan ステップの
後）、`$PROJECT_NAME`、`$PROJECT_DIR`、`$PR_BRANCH` などの変数は
[PARAMETERS.ja.md](PARAMETERS.ja.md#run-ステップで使える変数) を参照してください。

`run:` ステップはプルリクエストが持ち込んだコマンドをジョブの認証情報で実行する
ことになるため、`allow-run-steps: false` で禁止できます（「[設定の信頼](#設定の信頼)」
参照）。

### 環境変数と秘匿

`env_vars.state` は `init`（state バックエンド）に、`env_vars.commands` は
`plan` / `apply` / `destroy` と `run:` ステップに渡されます。各要素は `name` と、
固定値の `value` またはワークフロージョブの環境変数名 `value_from` を持ちます。
nikama 自身が設定する変数（`TF_CLI_CONFIG_FILE`、`TF_DATA_DIR`、`TF_IN_AUTOMATION`
など）は同名の指定より優先されます。

ステージの `filter_regex` に正規表現を指定すると、そのステージの出力の一致箇所が
ログと PR コメントで `<REDACTED>` に置き換えられます。`run:` ステップの出力と
`$NIKAMA_OUT` の内容も対象です。

```yaml
workflows:
  default:
    plan:
      filter_regex: 'password = ".*"'
      steps: [init, plan]
```

### イベントごとのコマンド

`workflow_configuration` は、GitHub のイベントごとに実行するコマンドの一覧です。
コメントと同じ書き方で、ウェイクアップワードは設定した単語とデフォルトの両方を
受け付けます。コメントと同様に `destroy` は拒否されます。

| キー | デフォルト | いつ |
|---|---|---|
| `on_pull_request_pushed` | `[nikama plan]` | PR のオープン、再オープン、push、レビュー準備完了 |
| `on_pull_request_closed` | `[nikama unlock]` | マージされずにクローズ、またはデフォルトブランチ以外へマージ |
| `on_commit_to_default` | `[nikama unlock]` | デフォルトブランチへマージ |
| `on_pull_request_to_draft` | `[]` | ドラフトへの変換。`allow_draft_prs` が `false` の間、空のリストは影響プロジェクトに対する `nikama unlock` を意味します |

同じワークフローの `skip_merge_check: true` は、`apply_requirements` の
`mergeable` をそのワークフローのプロジェクトでは確認しません。

## AWS 認証

ワークフローの `aws-actions/configure-aws-credentials` ステップで取得した
認証情報は、ロック、plan 保存、そしてプロジェクトごとの設定がない場合の Terraform
に使われます。プロジェクトごとに別の IAM ロールを使いたい場合は、プロジェクト
（または `generate_projects` とそのブロック）に `aws_role_to_assume` を書きます。

```yaml
projects:
  - name: app
    dir: infra/app
    aws_role_to_assume:
      aws_role_region: ap-northeast-1
      state: arn:aws:iam::123456789012:role/tf-state
      command: arn:aws:iam::123456789012:role/tf-apply
```

- nikama は GitHub Actions の OIDC トークン（`id-token: write` が必要）で
  `AssumeRoleWithWebIdentity` を呼び、`state` のロールを `init`（state
  バックエンド）に、`command` のロールを `plan` / `apply` / `destroy` に使います。
  どちらか一方だけでも構いません。
- `state` の認証情報は `-backend-config=access_key=...` などの引数として `init` に
  渡され、ログでは秘匿されます。そのため、plan と apply の両ステージが `init` で
  始まる必要があります。`command` の認証情報は環境変数で渡されます。
- `aws_cognito_oidc` を書くと、STS の代わりに Cognito ID プールから認証情報を
  取得します。`aws_role_to_assume` と組み合わせた場合は、Cognito の認証情報で
  各ロールを `AssumeRole` します（`session_duration` はそのセッション時間）。
  `aws_role_to_assume` がなければ、Cognito の認証情報をそのまま使います。
  この経路では `state` の認証情報も環境変数で渡されるため、`init` で始める
  制約はありません。

キーの一覧は [PARAMETERS.ja.md](PARAMETERS.ja.md#aws_role_to_assume) を参照して
ください。

## コメントコマンド

PR コメントの最初の空でない行がウェイクアップワードで始まると、コマンドとして
扱われます。

| コメント | 動作 |
|---|---|
| `nikama plan` | 影響するすべてのプロジェクトを plan |
| `nikama plan -p <project>` | プロジェクトを指定して plan。`-p` は繰り返し可、`-d <dir>` でディレクトリ指定。影響対象外のプロジェクトは選べません |
| `nikama plan --no-lock` | ロックを取らずに plan（「[PR ロック](#pr-ロック)」参照） |
| `nikama plan -- <args>` | `allowed_plan_args` で許可した引数を `terraform plan` に渡す（「[コメントでの追加引数](#コメントでの追加引数)」参照） |
| `nikama apply` / `nikama apply -p <project>` | すべて、または選んだプロジェクトを apply |
| `nikama lock` | plan せずにロックを取得（`-p` / `-d` で選択可） |
| `nikama unlock` | この PR が持つロックをすべて解放。`-p` / `-d` で選んだプロジェクトだけも可 |
| `nikama help` | コマンド一覧を表示 |

`nikama destroy` はコメントからは実行できず、手動実行専用です。コマンドを受け付ける
のはリポジトリに書き込み権限のあるユーザーだけです（「[コマンドを実行できる人](#コマンドを実行できる人)」
参照）。

### ウェイクアップワード

デフォルトでは `nikama` と `digger` の両方を受け付けます（大文字小文字を区別
しません）。`wakeup_word` はこのリストを置き換えるので、リポジトリ内の別の bot が
同じ単語に反応する場合や、より短い単語を使いたい場合に設定してください:

```yaml
wakeup_word: tf            # `tf plan`、`tf apply`、... だけを受け付ける
# 複数も可。先頭の単語がヘルプとコメントのフッターに使われる
wakeup_word: [tf, nikama]
```

各単語は空白を含まない 1 トークンである必要があります。`workflow_configuration`
のエントリと手動モードの `command` 入力は、設定した単語とデフォルトの両方を
受け付けるため、そこでは `digger plan` が引き続き動作します。他のキーと同様に、
`config-ref` が設定されている場合 `wakeup_word` は信頼された設定から読み込まれる
ため、プルリクエストがどのコメントで実行が始まるかを変更することはできません。

### コメントでの追加引数

コメントコマンドの `--` 以降はすべて `terraform plan` に渡されます。ワークフローの
plan ステップの `extra_args` の後ろに、環境変数展開なしで付加されます:

```
nikama plan -p app -- -target=module.vpc
nikama plan -p app -- -replace=aws_instance.web
nikama plan -- -refresh=false
```

この機能は `nikama.yml` で渡せるものを列挙するまで無効です。各引数は個別に
パターンと照合され、`*` は任意の文字列に一致します。そのため値は `-flag=value`
の形式で書いてください:

```yaml
allowed_plan_args:
  - "-target=*"
  - "-replace=*"
  - "-refresh=false"
```

リスト外の引数や、リストが空のときの任意の引数はコメントで拒否され、何も
実行されません。他のキーと同様に、`config-ref` が設定されている場合
`allowed_plan_args` は信頼された設定から読み込まれます。state の置き場所や
ロック方法を変えるもの（`-state=`、`-lock=false`、`-backend-config=`）は
含めないでください。

引数は選択されたすべてのプロジェクトに渡されるため、`-target` と `-replace` は
`-p` と組み合わせてください。アドレスが存在しないプロジェクトは、その行で
失敗します。`--no-lock` は `--` と併用できます。

`apply` がこれらをどう引き継ぐかは plan 保存の有無で変わります:

- plan 保存がある場合、保存された plan がすでにターゲット指定を含んでいるため、
  `nikama apply` はそれをそのまま apply します。実行コメントには plan 生成時の
  引数が記載されます。`nikama apply -- ...` は拒否されます。Terraform は
  保存済み plan と plan オプションの併用を受け付けないためです。
- plan 保存がない場合、`apply` は直前に plan を実行するため、同じ引数を
  渡してください: `nikama apply -p app -- -target=module.vpc`。

### ドラフトのプルリクエスト

`allow_draft_prs: false`（デフォルト）の場合、ドラフトのプルリクエストでは何も
実行されず、ロックも取得しません。ドラフトへの push は無視され、オープンな
プルリクエストをドラフトに変換するとロックが解放され（`converted_to_draft`）、
`nikama unlock` 以外のコメントコマンドはレビュー準備完了にするまで拒否されます。
レビュー準備完了（`ready_for_review`）は push と同じように扱われ、plan が走ります。

```yaml
allow_draft_prs: false
```

`true` にすると、ドラフトも通常のプルリクエストと同じように扱われます。

## PR ロック

PR ロックは、同じプロジェクトを 2 つのプルリクエストが同時に変更しないための
仕組みです。ロックはプロジェクト単位で、プルリクエスト番号を記録します。

- ロックは全プロジェクト分を事前に確認し、設定順に取得します。いずれかの
  プロジェクトを別のオープンな PR が保持している場合、新しいロックは取得しません。
  保持されているプロジェクトは *locked by #N*、その他はスキップとして報告され、
  この PR がすでに保持しているプロジェクトだけが実行されます。
- クローズ／マージ時と引数なしの `nikama unlock` では、現在影響を受ける
  プロジェクトだけでなく、PR が保持しているすべてのロックが解放されます。
  `auto_merge` の場合はマージした run が解放します。`nikama unlock -p <project>`
  はそのプロジェクトのロックだけを解放し、`nikama lock` は plan せずに影響を
  受ける（または `-p` / `-d` で選んだ）プロジェクトのロックを取得します。
- 別のオープンな PR が保持しているロックがこの経路で解放されることはありません。
  クローズされた PR が残したロックは、そのプロジェクトを必要とする次の PR が
  引き継ぎます。
- クローズ済み PR での `nikama unlock` には、クイックスタートのワークフローのように
  `refs/pull/N/head` を checkout する必要があります。

ロックを取得するタイミングは `pr_locks` で決まります:

- `on_plan`（デフォルト、`true` も同じ）は最初の plan 時にロックし、1 つの
  プルリクエストが最初の plan からクローズまたはマージまでプロジェクトを保持します。
  変更のない plan は apply するものがないため、run の最後にロックを返します。
- `on_apply` はすべてのプルリクエストが自由に plan でき、`apply` 時にだけロック
  します。その後はクローズ／マージまたは `unlock` までプロジェクトを保持します
  （同じ PR の以降の plan はロックを維持します）。`on_apply` を使う場合は、別の
  プルリクエストがすでに apply してマージした変更を含まない plan を apply できない
  よう、`apply_requirements` に `undiverged` を追加してください。
- `disabled`（`false` も同じ）はロックしません。

```yaml
pr_locks: on_apply
```

plan はロックを完全にスキップすることもできます。コメントで `nikama plan --no-lock`
を使うか、`no_lock_label` で指定した名前のラベルが付いたプルリクエストが対象です
（Renovate / Dependabot の設定が付けるラベルを指定してください）。このような plan
は別の PR が保持しているプロジェクトでも実行され、plan 対象プロジェクトについて
この PR が保持しているロックを解放します。そのため、たとえばすべてのディレクトリに
またがる Terraform やプロバイダのバージョン更新のように、plan を確認したいだけの
プルリクエストが誰もブロックしません。`nikama apply` は通常どおりロックを取得
します。保存された plan は、引き続き生成元のコミットに紐づきます。

```yaml
no_lock_label: dependencies
```

## ロックと plan 保存のプロバイダ

PR ロックと plan ファイルは自分のクラウドアカウントに置きます。ロックの置き場所は
`lock-provider`、plan の保存先は `upload-plan-destination` で選び、両者は独立して
います。plan 保存は省略でき、その場合 apply は直前に plan を実行します。plan 保存を
使うと、コメントで確認した plan がそのまま apply され、別のコミットで生成した plan
は拒否されます。

### AWS: DynamoDB ロック（デフォルト）

`lock-provider: aws`（デフォルト）は、`lock-table` で指定した DynamoDB テーブル
（デフォルト `DiggerDynamoDBLockTable`、Digger と共用）にロックを置きます。
テーブルは初回利用時に nikama が作成するため、ロールにはテーブルに対する
`dynamodb:GetItem`、`dynamodb:Query`、`dynamodb:UpdateItem`、`dynamodb:DeleteItem`
に加えて `dynamodb:DescribeTable` と `dynamodb:CreateTable` が必要です。
`CreateTable` を付与したくない場合は、パーティションキー `PK`（文字列）、
ソートキー `SK`（文字列）、オンデマンドキャパシティでテーブルを事前に作成して
ください。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: aws            # デフォルトなので省略可
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

### AWS: S3 ロック

`lock-provider: s3` はすべてを S3 に置き、DynamoDB の権限を必要としません。ロック
オブジェクトは `If-None-Match: *` 付きで作成されるため、2 つの実行が同じ
プロジェクトを同時に取得することはありません。ロールにはロックバケットに対する
`s3:PutObject`、`s3:GetObject`、`s3:DeleteObject`、`s3:ListBucket` が必要です。
ロックバケットは plan バケットと兼用できます。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: s3
          aws-lock-bucket: my-lock-bucket
          upload-plan-destination: aws
          upload-plan-destination-s3-bucket: my-plan-bucket
```

保存する plan ファイルのサーバーサイド暗号化は
`upload-plan-destination-s3-encryption-*` 入力で設定します。

### Google Cloud: Cloud Storage

AWS の認証ステップを `google-github-actions/auth` に置き換え、アクションの向き先を
Cloud Storage のバケットにします。サービスアカウントには両方のバケットに対する
`roles/storage.objectUser` が必要です。ロックオブジェクトと plan ファイルは Digger の
`gcp` プロバイダと互換性があります。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          lock-provider: gcp
          google-lock-bucket: my-lock-bucket
          upload-plan-destination: gcp
          upload-plan-destination-gcp-bucket: my-plan-bucket
```

### ロックなし

`lock-provider: noop`（または `nikama.yml` の `pr_locks: disabled`）はロックなしで
実行します。2 つのプルリクエストが同じ state に触れることが決してない場合にだけ
使ってください。

## apply の条件

apply の前に、各プロジェクトの `apply_requirements` が PR に対して確認されます。
各値は独立して適用されます:

- `mergeable`: GitHub が PR をマージ可能と報告していること。ブランチ保護が
  *blocked* と報告している場合は、必須レビューが揃っていて、nikama 自身のもの以外の
  すべての必須チェックランまたはステータスが成功している必要があります。これにより、
  必須チェックにした `digger/apply` が自分自身をブロックしません。ワークフローの
  `workflow_configuration.skip_merge_check: true` で、この条件だけを省略できます。
- `approved`: 作者以外の書き込み権限を持つユーザーによる承認レビューが 1 件以上
  あり、未解決の「changes requested」がないこと。それ以外のユーザーのレビューは、
  ブランチ保護と同様に無視されます。
- `undiverged`: ブランチがベースより遅れていないこと。

デフォルトは `[mergeable]` です。クローズ済みで未マージの PR は常に拒否されます。
手動実行とドリフト実行にはプルリクエストがないため、確認されません。

```yaml
projects:
  - name: app
    dir: infra/app
    apply_requirements: [approved, mergeable, undiverged]
```

## 自動マージとブランチ保護

`auto_merge: true` にすると、すべての apply が成功した run の最後に nikama が PR を
マージし、PR が持っていたロックを解放します。変更がなく apply をスキップした
プロジェクトも apply 済みとして扱われます。マージ方法は `auto_merge_strategy`
（`squash`（デフォルト）、`merge`、`rebase`）で選びます。

```yaml
auto_merge: true
auto_merge_strategy: squash
```

マージには、アクションが実行に使っているトークンを使います。デフォルトでは
ワークフローの `GITHUB_TOKEN` なので、マージは `github-actions[bot]` によって行われ、
ベースブランチの次の 2 つのブランチ保護設定がこれを拒否します:

- **Restrict who can push to matching branches**（または push やバイパスできる人を
  制限するルールセット）。マージは push として扱われ、`GITHUB_TOKEN` の背後にある
  GitHub Actions のアイデンティティはこのリストに追加できません。GitHub は
  `405` と "You're not authorized to push to this branch" を返し、ログには
  `auto-merge: merge failed` が出ます。`permissions:` を増やしても、"Allow
  specified actors to bypass required pull requests" を設定してもこれは変わりません。
- **Require status checks to pass** で、nikama のワークフロージョブ自体を必須
  チェックにしている場合。ジョブはマージ前に完了できないため、GitHub は
  "Required status check ... is expected" を返します。代わりに `digger/apply`
  コミットステータスを必須にしてください。nikama はマージ前にこれを success に
  設定します。

1 つ目のケースの回避策は、許可リストに追加できる GitHub App としてマージすることです:

1. GitHub App を作成します（Organization またはユーザー設定 → Developer settings）。
   リポジトリ権限は **Contents: read and write**、**Pull requests: read and
   write**、**Commit statuses: read and write**、さらに `drift-github-issues: true`
   でドリフト検知を使う場合は **Issues: read and write** が必要です。Webhook は
   不要です。
2. アプリをリポジトリにインストールし、ベースブランチの "Restrict who can push
   to matching branches"（ブランチ保護）またはバイパスリスト（ルールセット）に
   追加します。
3. App ID と秘密鍵をリポジトリシークレットに保存し、ジョブの先頭でインストール
   トークンを発行します。それを `github-token` として渡してください。nikama は
   マージだけでなく、すべての GitHub API 呼び出しにこのトークンを使います。
   ワークフローの例は [USE_CASES.ja.md](USE_CASES.ja.md#apply-が成功したら自動でマージする)
   にあります。

この場合、ワークフローの `permissions:` ブロックは `id-token: write`（クラウド
認証）にだけ関係します。アプリトークンは自身の権限を持っています。`GITHUB_TOKEN`
と違い、アプリトークンによるマージはベースブランチの `push` ワークフローを
トリガーするため、マージ後に apply するワークフローも通常どおり動きます。
許可リストに含まれるユーザーの personal access token でも同じように動きますが、
マージがその人のアカウントに紐づきます。

## PR コメント

実行の結果は PR コメントで報告します。コメントには、コマンドと run へのリンクと
開始時刻を含む見出し、プロジェクトごとの状態と追加／変更／削除／置換（import が
あればその列も）の件数を示す表、プロジェクトごとの折りたたまれた plan / apply
出力、`run:` ステップの追加出力、注記、コマンドのフッターが含まれます。長い出力は
切り詰められ、ジョブログへのリンクが付きます。

### コメントモード

`comment.mode` でコメントの単位を選びます:

- `single`（デフォルト）: 実行ごとに 1 件のコメントを投稿し、プロジェクトが
  完了するたびに編集します。GitHub のコメント上限（65,536 文字）を超える場合は
  複数のコメントに分割し、表は最初のコメントに置きます。各プロジェクトの出力には
  最低限の文字数を確保し、それでも収まらない場合は切り詰めるより分割を優先します。
- `per_project`: 実行ごと、プロジェクトごとに 1 件のコメントを投稿します。
- `latest`: 1 件のコメントを毎回の実行で上書きします。PR に残るコメントは常に
  最新の実行だけです。

```yaml
comment:
  mode: single
  show_empty_plans: table
```

`comment.show_empty_plans` は変更のないプロジェクトの表示を決めます。`table`
（デフォルト）は表の行だけ、`hide` は行も消し、`details` は plan 出力も含めます。

アクションの `reporting-strategy` 入力（Digger の名前: `comments_per_run`、
`per_project`、`latest_run_comment`）でも同じモードを選べますが、`nikama.yml` に
`comment.mode` が書かれていればそちらが優先されます。

### タイムゾーン

`timezone` に IANA タイムゾーン名を指定すると、plan・apply などの PR コメントに
表示する実行開始時刻を、指定した地域の時刻に変換できます。

```yaml
timezone: Asia/Tokyo
```

たとえば `2026-01-15 18:30 UTC` は `2026-01-16 03:30 JST` と表示されます。
デフォルトは `UTC` です。無効な名前を指定すると設定の検証でエラーになります。
夏時間のある地域では自動で切り替わります。すべてのコメントモードに適用されます。
ロックに保存する時刻や Terraform / OpenTofu の出力は変わりません。

### 古い plan コメントの折りたたみ

`comment.mode: single` と `per_project` では、plan の実行が完了し、最終結果を
投稿した後に、古い plan コメントを **outdated** として折りたたみます。対象は、
コメントに記録されたすべてのプロジェクトで、新しい plan が成功した（`changes`・
`state only`・`no changes` のいずれかになった）ものです。一部だけを再 plan した場合、他の
プロジェクトの結果が残っているコメントは表示を維持します。複数に分割された
コメントは実行全体の対象プロジェクトで判定し、プロジェクト別のコメントは
それぞれ独立して折りたためます。

折りたたむのは、同じ GitHub アカウントが投稿した、完了済みの古い nikama plan
コメントだけです。apply コメントと実行中の結果は表示を維持します。`latest` は
従来どおり既存のコメントを更新します。対象プロジェクトを記録するメタデータの
導入前に投稿されたコメントも、そのまま表示します。変更のない plan が表から
省略されている可能性があり、対象プロジェクト全体を確認できないためです。

折りたたみには GitHub GraphQL の `minimizeComment` を `OUTDATED` 指定で使います。
コメントは削除されず、展開して確認できます。トークンに折りたたみの権限がない場合は、
警告をログに出し、Terraform の実行結果は変更しません。

## 手動実行

`workflow_dispatch` のワークフローから、1 つのプロジェクトに対して `plan`、
`apply`、`destroy` を実行できます。`destroy` を実行できるのはこのモードだけです。
アクションに `mode: manual` と `command`、`project` の入力を渡します。ワークフローの
例は [USE_CASES.ja.md](USE_CASES.ja.md#手動で-plan--apply--destroy-する) にあります。

- `command` は `nikama plan` / `nikama apply` / `nikama destroy`（`digger ...` も可）、
  `project` は `nikama.yml` のプロジェクト名です。どちらも必須です。
- プルリクエストがないため、ロック、plan 保存、`apply_requirements`、
  `branch` フィルタ、PR コメント、コミットステータスは使われません。apply は
  直前に plan を実行し、plan と apply の出力はジョブログに表示されます。
- 設定は `config-ref` に関係なくチェックアウトから読み込まれます。
- `destroy` は `init`（apply ステージの先頭が `init` ならその `extra_args` 付き）に
  続けて `terraform destroy` を実行します。

GitHub Actions の外で試す場合は、同じ環境変数（`NIKAMA_MODE=manual`、
`NIKAMA_COMMAND`、`NIKAMA_PROJECT`）を設定して `nikama --local` を実行します
（「[バイナリを直接実行する](#バイナリを直接実行する)」参照）。

## ドリフト検知

`schedule` のワークフローで `mode: drift-detection` にすると、対象プロジェクトを
すべて plan し、変更があるプロジェクトを通知します。ワークフローの例は
[USE_CASES.ja.md](USE_CASES.ja.md#ドリフトを定期的に検知して通知する) にあります。

**対象プロジェクト** は次の順で絞られます。`drift_detection: false` の
プロジェクトは除外されます。`block-filters` 入力があれば、`generate_projects` の
ブロックのうち指定した `block_name` のプロジェクトだけが対象です。トップレベルと
プロジェクトの `drift_include_patterns` / `drift_exclude_patterns` は、プロジェクトの
`dir` に対する glob です。`branch` フィルタは使われません。

ドリフト実行はロックと plan 保存を使わず、`config-ref` に関係なくチェックアウトの
設定を読みます。plan が 1 つでも失敗するか通知に失敗すると、終了コードは `8` に
なります。

**通知先** は Slack か GitHub Issue のどちらか 1 つで、両方設定した場合は Slack が
使われます。通知先がない場合、ドリフトモードは終了コード `8` で終了します。

### Slack

`drift-detection-slack-notification-url` に incoming webhook を指定すると、
ドリフトしたプロジェクトごとに 1 通送ります。

````
<@U012AB3CD> ドリフトを確認してください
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

- 1 行目は `drift-slack-notification-prefix` です。`<@U012AB3CD>` の形式で
  メンションを入れられます。
- リソースは 20 件まで、plan は抜粋です。全文が必要なら
  `drift-slack-full-plan: true` で、このメッセージのあとに plan 全文を
  複数メッセージに分けて送ります。
- plan が失敗したプロジェクトは `:x: *Drift check failed:*` で始まる同じ形の
  メッセージになり、エラーの末尾が入ります。
- ドリフトか失敗が 1 つでもあると、最後にまとめを 1 通送ります。

````
:bar_chart: *Drift check summary:* acme/infra  —  12 projects checked
:warning: 2 drifted: `prod-network` (+1 ~2 -0 ±1), `prod-db` (+0 ~1 -0 ±0)
:x: 1 failed: `staging-eks`
:white_check_mark: 9 clean
<https://github.com/acme/infra/actions/runs/123|Workflow run>
````

### GitHub Issue

`drift-github-issues: true` にすると、ドリフトしたプロジェクトごとに
「Drift detected in project: <name>」という Issue を作ります（`issues: write` が
必要）。本文は次の形です。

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

- `drift-github-issue-label`（デフォルト `digger`）のラベルをすべて持つ同名の
  未解決 Issue があれば、その本文を更新します。初回検知の日時は引き継がれ、
  前回から変更数が変わった日はその旨をコメントします。ドリフトが解消しても
  自動では閉じません。
- plan が失敗したプロジェクトは「Drift check failed in project: <name>」という
  Issue を同じ方式で作成・更新します。`drift-github-issues-on-error: false` で
  ログだけにできます。

## セキュリティ

### コマンドを実行できる人

実行はプルリクエストの `nikama.yml` と Terraform コード（プロバイダを含む）を
ワークフローの認証情報で実行するため、実行を開始することはリポジトリ内でコードを
実行することと同等です。そのため、コメントコマンド（`nikama plan`、`nikama apply`
など）はリポジトリロールが `write`、`maintain`、`admin` のユーザーからのみ
受け付けられ、実行時にコラボレーター権限 API で確認されます。それ以外の人からの
コマンドには短いコメントで返答し、ワークフローは 0 で終了します。`nikama help`
には誰に対しても応答します。

README のクイックスタートの `if:` ガードは、リポジトリ外からのコメントでランナーを起動
しないための最適化にすぎません。`COLLABORATOR` と `MEMBER` には読み取り専用の
ユーザーも含まれるため、本当に効いているのは nikama 内部の権限チェックです。

`pull_request` イベントにはこのような確認は不要です。GitHub はフォークからの
プルリクエストでトリガーされたワークフローに読み取り専用トークンを渡し、OIDC
トークンを渡しません。また、リポジトリ自身のブランチには書き込み権限のある
ユーザーしか push できません。

### 設定の信頼

デフォルトでは `nikama.yml` はチェックアウトから読み込まれ、プルリクエストの実行では
プルリクエスト自身のバージョンになります。次の 2 つの入力でこれを厳しくできます:

- `config-ref: default` は、リポジトリのデフォルトブランチ（または任意の git ref）
  から GitHub API 経由で設定を読み込みます。これにより、プルリクエストはレビュー済みの
  設定で実行されます。`run:` ステップ、ワークフロー、`apply_requirements`、
  `aws_role_to_assume` は PR 自身からは変更できません。`nikama.yml` の変更は
  マージ後に有効になり、新しいプロジェクトを追加する PR はマージ後に plan されます。
  `generate_projects` は引き続きチェックアウト内のディレクトリを探索します。この
  入力はプルリクエストの実行にのみ適用され、手動実行とドリフト実行はチェックアウトを
  読みます。
- `allow-run-steps: false` は、どこから読み込んだ設定であっても `run:` ステップを
  含むものを拒否します。

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          config-ref: default
          allow-run-steps: "false"
```

### プロバイダの制限

`terraform plan` はプロバイダのバイナリを実行するため、プロバイダを追加する
プルリクエスト（`hashicorp/external` や、別のレジストリ・名前空間のもの）は
ジョブの認証情報で任意のコードを実行できてしまいます。`allowed-providers` で
インストールできるものを制限します:

```yaml
      - uses: kangaechu/tf-nikama@v0.13.0
        with:
          allowed-providers: "hashicorp/aws, hashicorp/random, app.terraform.io/myorg/*"
```

エントリはプロバイダのソースアドレスで、`namespace/type` は
`registry.terraform.io/namespace/type` を意味し、`*` は任意のセグメント全体を
置き換えられます。nikama はこのリストを Terraform CLI 設定（`direct` メソッドと
その `include` リストを持つ `provider_installation`）に変換し、
`TF_CLI_CONFIG_FILE` を通じてすべての `terraform` / `tofu` 呼び出しに渡します。
これにより `init` は、子モジュールが要求するプロバイダも含め、リスト外の
プロバイダを何もダウンロード・実行する前に拒否します。組み込みプロバイダ
（`terraform_data`）には影響しません。

- `nikama.yml` にもトップレベルの `allowed_providers:` リストを置けます。これは
  ワークフロー入力を狭めることしかできません。`allowed-providers` に含まれない
  エントリは警告付きで無視され、何も残らないリストはエラーになります。ワークフロー
  入力がない場合は `nikama.yml` のリストが単独で適用されますが、これは `config-ref`
  と組み合わせた場合にのみ意味があります。
- 既存の CLI 設定（`TF_CLI_CONFIG_FILE`、`~/.terraformrc`、`~/.tofurc`）は維持され、
  拡張されます。すでに `provider_installation` ブロック（ファイルシステムまたは
  ネットワークミラー）がある場合は、そちらに `include` リストを書き、
  `allowed-providers` は未設定にしてください。`TF_PLUGIN_CACHE_DIR` は引き続き
  動作します。

### 誰から何を守るか

| トリガー | PR 作者 | 作者のコードを実行するもの | 保護 |
|---|---|---|---|
| `issue_comment` | 誰でも（フォーク、読み取り専用） | なし: コマンドには書き込み権限が必要 | 書き込み権限チェック（組み込み） |
| 信頼できない PR に対するメンテナの `issue_comment` | フォーク、読み取り専用 | PR の Terraform コード。`config-ref` がなければその `nikama.yml` も | `config-ref`、`allow-run-steps`、`allowed-providers` |
| `pull_request` | フォーク | 実質なし: 読み取り専用トークン、OIDC トークンなし、シークレットなし | GitHub |
| `pull_request` | 同一リポジトリの書き込み権限者 | PR のワークフローファイル、つまりすべて | nikama では解決不可: 書き込み権限を信頼するか、`on.pull_request` をやめてブランチ保護付きのコメントコマンドを使うか、保護された GitHub Environment でクラウドロールを制限する |

コメントのみでトリガーする構成では、`config-ref: default` と `allowed-providers`
は書き込み権限のあるユーザーに対しても有効です。どちらを変更するにもデフォルト
ブランチへのマージが必要になるためです。

### リリース資産の検証

バイナリ自体も実行前に検証されます。アクションはダウンロードしたリリースを
リリースの `SHA256SUMS` と、リリースワークフローに対して GitHub が署名した
ビルド来歴（provenance）attestation の両方で検証するため、公開後に差し替えられた
資産は拒否されます。attestation の検証にはランナーの `gh` を使い、
`verify-attestation: false` で省略できます（`SHA256SUMS` の検証は常に行います）。
手元でリリースを検証するには:

```sh
gh attestation verify nikama-linux-x86_64.tar.gz --repo kangaechu/tf-nikama
```

## バイナリを直接実行する

### 環境変数

アクションは入力をすべて環境変数に変換してバイナリに渡します。バイナリを直接
実行する場合は同じ変数を設定してください。`NIKAMA_*` 名と Digger 互換名の両方が
ある変数は `NIKAMA_*` が優先されます。主なものは次のとおりで、一覧は
[PARAMETERS.ja.md](PARAMETERS.ja.md#バイナリ-フラグと環境変数) を参照してください。

| 変数 | 用途 |
|---|---|
| `GITHUB_TOKEN`、`GITHUB_CONTEXT`、`GITHUB_REPOSITORY` | PR モードで必須 |
| `NIKAMA_MODE` | `` / `manual` / `drift-detection` |
| `NIKAMA_COMMAND`、`NIKAMA_PROJECT` | 手動モード |
| `LOCK_PROVIDER`、`NIKAMA_LOCK_TABLE`、`AWS_S3_LOCK_BUCKET`、`GOOGLE_STORAGE_LOCK_BUCKET` | PR ロック |
| `PLAN_UPLOAD_DESTINATION`、`AWS_S3_BUCKET`、`GOOGLE_STORAGE_PLAN_ARTEFACT_BUCKET` | plan 保存 |
| `NIKAMA_CONFIG_REF`、`NIKAMA_ALLOW_RUN_STEPS`、`NIKAMA_ALLOWED_PROVIDERS` | 設定の信頼とプロバイダの制限 |

### ローカルでの検証

`--validate` は設定を読み込んで検証し、プロジェクトの一覧（`generate_projects` で
生成されたものを含む）を表示して終了します。`--local` は GitHub Actions の検出を
スキップします:

```sh
nikama --validate --local
```

手動モードもローカルで実行できます。`NIKAMA_MODE=manual`、`NIKAMA_COMMAND`、
`NIKAMA_PROJECT` を設定し、クラウドの認証情報を用意したうえで `nikama --local` を
実行してください。

### 終了コード

| コード | 意味 |
|---|---|
| `0` | 正常終了、または何もすることがない（扱わないイベント、対象プロジェクトなし、権限のないユーザーからのコメント） |
| `1` | 設定エラー（`nikama.yml` の読み込み・検証の失敗、手動モードの入力不足） |
| `2` | ロックプロバイダの初期化エラー |
| `3` | GitHub コンテキストの解析エラー |
| `4` | 初期化エラー |
| `6` | イベントエラー |
| `7` | コマンドエラー（手動モードで `plan` / `apply` / `destroy` 以外を指定） |
| `8` | 1 つ以上のジョブが失敗（apply の失敗、ドリフト検知の通知先未設定や通知失敗を含む） |
| `10` | GitHub Actions の外で実行された（`--local` なし） |

アクションが扱わないイベント（たとえば PR モードに届いた `push` や
`workflow_run`）は無視され、終了コード `0` になります。
