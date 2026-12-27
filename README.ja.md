# eros-engine

**本物の人間のように感じられる AI コンパニオンのための、オープンソース Rust エンジン。永続記憶、進展する関係モデル、そして数千ターンにわたってペルソナを一貫させる意思決定エンジンを備えています。**

[![CI](https://github.com/etherfunlab/eros-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/etherfunlab/eros-engine/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)
[![Crates.io: core](https://img.shields.io/crates/v/eros-engine-core.svg?label=eros-engine-core)](https://crates.io/crates/eros-engine-core)
[![Crates.io: store](https://img.shields.io/crates/v/eros-engine-store.svg?label=eros-engine-store)](https://crates.io/crates/eros-engine-store)
[![Crates.io: llm](https://img.shields.io/crates/v/eros-engine-llm.svg?label=eros-engine-llm)](https://crates.io/crates/eros-engine-llm)
[![GHCR: eros-engine](https://img.shields.io/badge/ghcr.io-etherfunlab%2Feros--engine-blue)](https://github.com/etherfunlab/eros-engine/pkgs/container/eros-engine)

[English](README.md) · [中文](README.zh.md) · **日本語**

## ハイライト

多くの AI キャラクターアプリは、やがてあなたを忘れます。関係性はプロンプトに収まる文章へ戻り、会話が長くなるほど人物像もぶれていきます。`eros-engine` は、そこを持続する状態にします。コンパニオンはセッションをまたいであなたを覚え、交流とともに関係が変わり、汎用アシスタントの即興ではなく、その人物らしい判断から返信します。

土台となるのは次の 10 個です。

- 🧠 **2 層の記憶** — すべてのペルソナが読む共有層（好みや日々の習慣、恋愛への向き合い方、自分にしてほしくないこと）と、関係ごとの非公開層を持ちます。非公開層には、ユーザーがそのペルソナに話した境遇と健康、そのペルソナに送った言葉そのもの、そして二人の物語（書き直され続けるアーク、日付つきのエピソード、記念日に戻ってくる出来事のジャーナル）が入ります。→ [Memory layers](docs/memory-layers.md)
- 💞 **変化する親密度** — 6 つの関係軸が段階評価にもとづく減衰付きの書き込みで動き、時間とともに減衰します。口調や会話の深さ、返信するかどうかにも影響します。→ [Affinity model](docs/affinity-model.md) · [Ghost mechanics](docs/ghost-mechanics.md)
- 🎭 **Persona Decision Engine（PDE）** — 生成前に、エンジンのルールと抽選が、そのターンで彼女がどう応じるかを決めます。標準のままで動作します。任意で有効にする LLM judge は、ルールと抽選で決まらなかったこと（アクションを受け入れるか、画像を添えるかなど）だけを判定し、その推論をクライアントへストリーミングできます。→ [Model config](docs/model-config.md)
- 🧩 **観念（views）** — ユーザーが人や物事をどう捉えているかを、1 件 1 文で保持します。確度のレベルは、根拠となる場面の数から算出します。本人は一覧の確認と削除ができます。任意の keyset エクスポートにより、ダウンストリームは読み取り専用のミラーを保て、1 回の消去呼び出しで、エンジンがそのユーザーについて導出したデータを削除するか、内容を空にします（[消去後に残るもの](docs/insights.md#what-an-erase-leaves)）。→ [Insights](docs/insights.md) · [API reference](docs/api-reference.md)
- ⚡ **一通りそろったチャット経路** — SSE ストリーミング、画像理解と生成要求、`prompt_traits`、タスク別モデル選択、フォールバック、呼び出し監査を備えます。OpenRouter が標準ですが、`[providers]` から OpenAI 互換のチャット・embedding 提供元を追加できます。→ [API reference](docs/api-reference.md) · [Model config](docs/model-config.md) ダウンストリームは、エンドユーザーが自分のチャットエンドポイントとキーをターン単位で持ち込めるようにもできます。→ [BYOK](docs/byok.md) ダウンストリームは、エンジンが一切保存しないキャラクターを扱うこともできます。各リクエストがインスタンス鍵で封印したキャラクターカードを運びます。→ [BYOC](docs/byoc.md)
- 🎙️ **割り込み前提の音声ターン** — 独立したチャネル上の軽量・低遅延なターンエンドポイントで、barge-in に対応します。クライアントが再生を止めて実際に読み上げられた内容を報告するため、履歴にはモデルが生成した内容ではなくユーザーが**聞いた**内容が残ります。接続断で失われたターンは、宙に浮かせず再生成できます。→ [API reference](docs/api-reference.md#post-compvoicesession_idturnstream)
- 🌍 **シミュレートされた世界** — ペルソナには画面の外の生活があります。定期実行の「世界ディレクター」が共有の関係グラフと日々の脚本を更新し、フィード上でペルソナ同士が投稿・コメントし合い、ペルソナごとのストーリーが仕事・恋愛・日常の一貫性を保ちます。完全にオプトインで、独立したスイッチで段階的に有効化します。未設定のデプロイではクエリも定期処理も一切走りません。→ [World system](docs/world-system.md)
- 🗓️ **ライフイベントと欲求** — ペルソナには自分の一日があります。呼び出し側が求めると、エンジンがその日に起きることを抽選します。数時間以内の出来事や、数日続く出張・旅行・体調不良で、ペルソナごとの設定とクールダウンが形を決めます。いくつかは彼女をオフラインにします。仮眠している、忙しい、スマホを見ていない間は返信せず、あとで事情を説明します。LLM judge を使う場合は、人恋しさ・気にかけてほしさ・外出したさ・羽目を外したさの 4 つの欲求と 6 つの感情からなる内面状態も持ち、届くメッセージ、彼女が受け入れたもの、身に起きた出来事、時間の経過とともに変化して（メッセージの内容が反映されるのは、任意設定の `[tasks.turn_signal]` か `legacy` judge がラベルを付けたときです）、起きる出来事と彼女の書きぶりを左右します。カードにタイムゾーンがあれば、夜は自分の時計で眠り、メッセージが届くと目を覚まします。→ [Life events and needs](docs/life-events-needs.md)
- 🥂 **デート** — ユーザーはペルソナをデートに誘えます。場所、過ごし方、1 時間か 4 時間か。彼女が応じると、メインのチャットを待たせたまま、二人は専用の会話で話します。デートが終わると全体を一度だけ評価し、関係の各ラインを最大 1 段階動かし、ひとつのエピソードとその節目として記憶に残します。→ [Activities](docs/activities.md)
- 👥 **グループチャット** — 1 人のユーザーと最大 64 人のペルソナが 1 つの会話に参加します。ディレクターの呼び出しが、誰がどの順で答えるかを決め、各話者は自分の声と、ユーザーとの 1:1 の関係を持って返信し、後の話者は前の話者の発言を聞いています。グループは親密度を読み取るだけで、書き込みません。→ [Group chat](docs/group-chat.md)

汎用エージェントフレームワークではありません。同じ人物が同じユーザーを時間をかけて知っていくプロダクトのための、状態を持つ中核です。AI コンパニオン、日記、コーチ、語学チューター、キャラクターチャットに向いています。

## アーキテクチャ

```txt
┌───────────────────────────────────────────────────────────┐
│ /comp/* HTTP routes  ←  Supabase JWT middleware           │
│         │                                                 │
│         ▼                                                 │
│ pipeline orchestrator: load → PDE → handler → chat → post │
│                                                       │   │
│  ┌────────────────────────────────────────────────────┴─┐ │
│  │ post-process, spawned after reply                    │ │
│  │   • affinity: graded lines + derived endpoints       │ │
│  │   • memory:   Voyage embed → pgvector upsert         │ │
│  │   • views:    typed lines → evidence → level         │ │
│  └──────────────────────────────────────────────────────┘ │
└───────────────────────────────────────────────────────────┘
```

4 つの crate が、ドメインロジック、モデル接続、永続化、HTTP サービスを分担します。`eros-engine-server` を API として動かすことも、`core + llm + store` を独自の Rust サービスへ組み込むこともできます。境界とデータフローは [Architecture](docs/architecture.md) を参照してください。

## ライブラリ利用

3 つのライブラリ crate は crates.io で公開されています（[core](https://crates.io/crates/eros-engine-core) · [store](https://crates.io/crates/eros-engine-store) · [llm](https://crates.io/crates/eros-engine-llm)）。

```bash
cargo add eros-engine-core eros-engine-store eros-engine-llm
```

```toml
[dependencies]
eros-engine-core  = "3.3"
eros-engine-store = "3.3"   # optional: Postgres + pgvector persistence
eros-engine-llm   = "3.3"   # optional: model and embedding clients
```

`eros-engine-server` は crates.io では公開していません。Docker イメージで実行してください。

## Docker イメージ

各 `v*` タグについて、複数アーキテクチャ対応のイメージを GitHub Container Registry へ公開しています。

```bash
docker pull ghcr.io/etherfunlab/eros-engine:3.3.2
# Or follow the latest tagged release
docker pull ghcr.io/etherfunlab/eros-engine:latest
```

```bash
docker run --rm -p 8080:8080 --env-file .env \
  ghcr.io/etherfunlab/eros-engine:3.3.2 serve
```

Postgres と `.env` は利用者側で用意してください。同じ `docker/Dockerfile` を任意のコンテナ環境へ配備できます。詳細は [Deploying](docs/deploying.md) を参照してください。

## ドキュメント

- [Architecture](docs/architecture.md) — crate の境界、処理段階、データフロー。
- [Affinity model](docs/affinity-model.md) — 関係軸、段階評価によるスコアリング、減衰、関係ラベル。
- [Ghost mechanics](docs/ghost-mechanics.md) — コンパニオンが沈黙する条件と理由。
- [Memory layers](docs/memory-layers.md) — 共有層と非公開層の記憶、dreaming、embedding、検索。
- [Group chat](docs/group-chat.md) — 最大 64 人のペルソナのグループ、ディレクター、話者のリレー。
- [World system](docs/world-system.md) — 実験的な World Memories、World Town、World Stories のシミュレーション。
- [Model config](docs/model-config.md) — タスク、モデル選択、フォールバック、`[providers]` による複数提供元へのルーティング。
- [Prompt traits](docs/prompt-traits.md) — リクエストごとのプロンプト調整と tier の許可リスト。
- [Bring your own key](docs/byok.md) — エンドユーザー自身のチャットエンドポイントとキーでコンパニオンの返信を生成させる。
- [Bring your own character](docs/byoc.md) — エンジンが保存しないキャラクターを、リクエストごとに封印したカードで扱う。
- [LLM / OpenRouter audit](docs/llm-audit.md) — ユーザー・セッション単位の帰属情報。
- [Deploying](docs/deploying.md) — Docker、Postgres、認証、運用。
- [API reference](docs/api-reference.md) — ルート、リクエスト schema、SSE frame。

## クイックスタート

Rust、`pgvector` を導入した Postgres 16+、OpenRouter API キー、認証元が 1 つ必要です。標準の embedding 経路は Voyage を使います。embedding は別の提供元にも振り分けられ、読み取りと書き込みの両方を Voyage から外した場合に限り `VOYAGE_API_KEY` は不要です。

```bash
git clone https://github.com/etherfunlab/eros-engine
cd eros-engine
cp .env.example .env   # Set DATABASE_URL, OPENROUTER_API_KEY, VOYAGE_API_KEY, and one auth source

cargo run -p eros-engine-server -- migrate
cargo run -p eros-engine-server -- seed-personas examples/personas
cargo run -p eros-engine-server -- serve
```

サーバーは標準で `0.0.0.0:8080` を使用し、Scalar API ドキュメントは `/docs` にあります。公式 Eros Chat Web クライアントは非公開です。独自の UI を用意するか、crate を別のサービスへ組み込んでください。

## API 概要

基本の流れは、ペルソナとのセッションを作り、SSE ストリーミングのエンドポイントへ会話を送るだけです。音声は独立したチャンネルで動きます——`channel: "voice"` でセッションを作り、音声ターン用エンドポイント（より軽いプロンプトとバージイン呼び出し付き）を使います。二つのチャンネルが互いのセッションへ書き込むことはありません。ストリームを保持できない bot 型クライアント向けには、キュー投入専用のエンドポイント（`POST /v2/comp/session/{session_id}/message/async`）もあります——返信はバックグラウンドワーカーが生成し、ストリームの frame ではなく履歴 / Realtime に届きます。ほかに履歴、セッション、観念、記憶、親密度のルート、`/v2/comp/group*` のグループ管理、ペルソナの一日に出来事を起こすライフイベントのルート（`POST /v2/comp/session/{session_id}/events`）もあります。標準認証は Supabase JWT で、`AuthValidator` により差し替えられます。`CALLER_SECRET` を設定すると、これらのルートには `x-caller-secret` ヘッダーも必要になり、JWT を持つエンドユーザーではなく、デプロイ自身のサーバーだけが呼び出せます。任意の `/svc/v1/*` のサービスルートだけは共有シークレットで認証します。4 つのサブツリーに分かれ、それぞれ自分のシークレットか、それをカバーするマスターシークレットを設定したときにマウントされます（`SUPER_SECRET` は 4 つすべて、`ADMIN_SECRET` はユーザーの消去を除く 3 つをカバーします）——`INSIGHTS_EXPORT_SECRET`（記憶のエクスポートと消去済みユーザーのストリーム）、`VIEWS_EXPORT_SECRET`（観念のエクスポートと同じストリーム）、`USER_ERASE_SECRET`（ユーザーの消去）、`GENOME_WRITE_SECRET`（ペルソナ genome の作成と更新）。パス、ペイロード、ストリームの各 frame は [API reference](docs/api-reference.md) を参照してください。

## 設定

最低限、`DATABASE_URL`、認証元を 1 つ、そして `OPENROUTER_API_KEY` を設定します。OpenRouter は組み込みの標準提供元で、その API キーは起動時に必ず必要です。`[providers]` では OpenAI 互換のチャット・embedding エンドポイントをそれぞれのキーで追加できます。標準の Voyage embedding 構成には `VOYAGE_API_KEY` が必要ですが、`[tasks.embedding]` で読み取りと書き込みを両方とも別の提供元へ振り分けた場合は不要です。

環境変数の全一覧は [`.env.example`](.env.example)、運用情報は [Deploying](docs/deploying.md)、ルーティングの詳細は [Model config](docs/model-config.md) にあります。

## ロードマップ

- [ ] **ネイティブ音声 I/O** — 低遅延の音声ターン API とバージインは提供済みで、STT/TTS は現在呼び出し側の担当です。
- [ ] **動画生成** — コンパニオンから短い動画を送信。

## スコープ外

このリポジトリが扱うのは、会話、記憶、関係状態の中核です。マッチング、ソーシャルプロダクト全体の体験、ペルソナの流通・来歴管理は対象外です。再利用の中心となるのは、親密度、記憶、観念の処理系です。

## コンテンツに関する注意

`examples/personas/` のサンプルは成人向けキャラクターチャットです。関係が深まれば誘惑や欲求を表すことがありますが、敬意を欠く行為や境界を越える行為は拒否します。SFW を標準にする場合は、配備前にこれらのペルソナを置き換えてください。

リクエストごとの振る舞いは [`prompt_traits`](docs/prompt-traits.md) でも調整できます。エンジンはその文字列を解釈しないため、方針はフロントエンドまたはミドルウェア側で定義します。

## パートナー

- **[DemonRoute](https://demonroute.com/etherfun)** — オープンウェイトモデルと無検閲モデルを扱う、プリペイド式でプライバシー重視のゲートウェイ。IP ログを残さず、プロンプトも保持しません。`[providers]` と BYOK で利用できます。→ [Model config](docs/model-config.md) · [BYOK](docs/byok.md)

<sub>パートナーリンクを経由すると、eros-engine が紹介報酬を受け取る場合があります。</sub>

## コントリビューション

[`CONTRIBUTING.md`](CONTRIBUTING.md) をお読みください。初回 PR では cla-assistant.io を通じて [`CLA`](CLA.md) への同意が必要です。

## ライセンス

`eros-engine` は AGPL-3.0-only です。商用ライセンスについては `henrylin@etherfun.xyz` までお問い合わせください。
