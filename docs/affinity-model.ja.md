# 親密度モデル

[English](affinity-model.md) · [中文](affinity-model.zh.md) · [日本語](affinity-model.ja.md)

## 1. 概要

Affinity(親密度)は、セッション(会話単位の関係)ごとに保持される6軸のベクトルである。各軸の値は範囲に収まり、更新のたびにクランプされる。`warmth` と `patience` は `[0, 1]`、4本のライン軸は `[下限, 1]` で、下限は所属するラインのもの(bond は `−0.62`、chemistry は `−0.35`)である。値が変化するのは、テキストチャンネルの `product_qa` 以外のチャットターンに限られる。voice チャンネルのターンと `product_qa` ターンでは、親密度イベントは一切書き込まれない。グループチャットのターンも同様で、グループは各メンバーの親密度を読み取るだけで、書き込まない。ターンではない変化は 3 つある。回答された生活選択によるティア降格([生活選択による降格と冷戦中の半減](#生活選択による降格と冷戦中の半減)を参照)、精算されたデートに対する 1 回きりの判定([デート](#デート)を参照)、そして受け入れられた別れ話が chemistry ラインに払わせる代償([別れ話の代償](#別れ話の代償)を参照)である。

6軸の上に、各セッションは[関係ステータス](#6-関係ステータス)を1つ保存する。ペアが互いに何であると決めたかを表し、生活選択と2つのユーザーアクションだけが動かす。その上に冷戦のフラグが重なることがある。さらに [goodwill](#goodwill) を1つ保存する。彼女がユーザーという人をどう見ているかを表し、ジャッジが採点したターンで動き、いくつかの結果の確率だけを変える。

ジャッジ(LLM 評価器)が返すのは、グレードやレベルといった離散的な区分による順序尺度のみである。実数値、ラベル、ティア遷移の判定は、すべてエンジンが担う。数値を決定する唯一の主体はエンジンである。

6軸は次の3グループに分かれる。本ドキュメントも、この3グループを軸に構成する。

- 基礎ペア(base pair): `warmth`(温かさ) / `patience`(忍耐力)
- Bond ライン(友情線): `trust` / `intrigue`
- Chemistry ライン(恋愛線): `intimacy` / `tension`

以下では、まずこの3グループをそれぞれ解説し(§2)、値が変化する仕組み(§3)、基礎ペアの導出に用いる定数(§4)、ティアとラベル(§5)、関係ステータス(§6)、goodwill、親密度の利用先(§7)、`affinity.rs` と `scope.rs` の対比(§8)、永続化と API(§9)、調整パラメータ(§10)、ソースマップ(§11)の順に説明する。

## 2. 6軸を3グループに分ける

### 2.1 基礎ペア — warmth と patience

基礎ペアは蓄積される状態ではない。判定対象のターンごとに、ジャッジは各エンドポイントの絶対的な**レベル**を1つ報告する。1 = 冷たい/短気、2 = ベースライン(判定の圧倒的多数を占める)、3 = 明確に温かい/入れ込んでいる。エンジンは、このレベルから連続値を導出する。

```
base(level)  = (level − 1) / 3                          ∈ {0, 1/3, 2/3}
B(x)         = 1 + λ·(x − 0.35)                         λ = (1.5−1)/(1−0.35) = 10/13
decay(Δt)    = max(FLOOR, 1 − RATE·days)                Δt since updated_at

warmth   = clamp01( max(base(w_level)·B(chemistry), φ·chemistry) × decay )
patience = clamp01( max(base(p_level)·B(bond),      φ·bond)      × decay )
```

この結合は**相関ではなく増幅を表す**。Chemistry が深いほど表現が温かくなり、Bond が深いほど忍耐力が高まる。

bond が低く chemistry が高い組み合わせからは、「ツンデレ」の語調(短気だが温かい)が自然に生まれる。bond が高く chemistry が低い組み合わせからは、「長年の友人」の語調(忍耐強いが素っ気ない)が生まれる。プロンプト側での場合分けは一切ない。どちらも、モデルがこの導出式に沿って値を計算した結果として自然に生まれる語調であり、語調ごとにプロンプトを書き分けているわけではない。

セッション開始直後のデフォルト値は、両軸とも ≈ 0.244(レベル2の減衰済み基礎値)である。見知らぬ相手に対しては、最初から忍耐力があまりない。これは意図した設計である。

基礎ペアはユーザーがターンごとに「体感する」値であり、以下に直接反映される。

- `[relationship]` プロンプトセクション(ペアに関係ステータスも合成関係も冷戦もないとき。[§6.6](#66-relationship)参照): warmth × patience をそれぞれ 0.5 で分割した四象限。各セルの4語はプロンプト内の実際の文字列であり、そのまま引用する。

  | | patience ≥ 0.5 | patience < 0.5 |
  |---|---|---|
  | **warmth ≥ 0.5** | 好朋友 | 快被磨光耐心的朋友 |
  | **warmth < 0.5** | 没什么交情的人 | 死对头 |

  Bond/Chemistry のティアとは独立している。どちらかの軸がそのリクエストのスコープ外にある場合、または親密度の行がまだ存在しない場合は省略される。

- `[mood]` の cold ゲート(warmth ≤ 0.2 で cold-tone ディレクティブ、patience < 0.35 で impatient ディレクティブ)と、ターンごとのダイスの veto 判定(同じ下限を使う)。

- PDE ジャッジに提示される patience バンド: low [0, 0.35)、mid [0.35, 0.65)、high [0.65, 1]。

コード上では、これらを **derived endpoints(導出エンドポイント)** と呼ぶ。保存されている `warmth` / `patience` カラムは導出結果のマテリアライズドキャッシュであり、時間減衰が適用されるたびに再計算される。各行で正とするデータは、4本のライン軸 + 2つのジャッジレベル(`warmth_grade` / `patience_grade`、`1..=3`) + `updated_at` である。

### 2.2 Bond ライン — trust と intrigue

`trust` は話題の深さと自己開示の意思を表す。`intrigue` は好奇心、フォローアップの質問、ゴーストを避ける動機を表す。

```
bond = (trust + intrigue) / 2   ∈ [−0.62, 1]
```

友情とは、信頼に持続的な関心が加わったものである。0 以上のティアは5段階あり、ラベルは `acquaintance` / `friend` / `close_friend` / `confidant` / `soulmate` である(snake_case でシリアライズされる)。0 未満にはさらに3段階あり、そのうち2つが `dislike` と `hatred` である(§5参照)。

### 2.3 Chemistry ライン — intimacy と tension

`intimacy` は内輪ネタ、あだ名、以前の細かな内容への言及を表す。`tension` は駆け引き、遊び心のある摩擦、ツンデレの余地を表す。

```
chemistry = (intimacy + tension) / 2   ∈ [−0.35, 1]
```

恋愛とは、親密さに緊張感が加わったものである。0 以上のラベルは `spark` / `flirtation` / `crush` / `lover` / `beloved` である。0 未満にはさらに2段階あり、そのうち1つが `resentment` である。

構造上、どちらのラインにも基礎ペアは含まれない。ラインは基礎ペアの**入力**であり、その逆ではない。4.0 以降、両ラインに共有部分はない。

セッション開始直後は4本のライン軸がすべて 0 であり、bond = chemistry = 0、どちらもティア1となる。独立した「見知らぬ人」状態は存在せず、ティア1は `acquaintance` + `spark` と解釈できる。

## 3. 値が変化する仕組み

ライン軸と基礎ペアでは、値が変化する経路も、時間経過の扱いも異なる。以下では、ジャッジプロトコル(3.1)、ライン軸の書き込みパイプライン(3.2)、時間経過の扱い(3.3)、値が変化しないターン(3.4)の順に説明する。

### 3.1 ジャッジプロトコル(順序尺度のみ)

ライン軸については、軸ごとに整数の**グレード** 0〜4 と**方向**("up"/"down")を報告する。基礎ペアについては、エンドポイントごとに絶対的な**レベル** 1〜3 を報告する。

- **グレードの基準。** 0 = 何も起きなかった(判定の圧倒的多数を占める)。1 = 小さいが実質的な変化。2 = 明確な後押し、または明確な傷。3 = まれな重要な瞬間。4 = マイルストーン(極めてまれ)。

- **方向。** "up" または "down"。ネガティブな瞬間には積極的に判定を出すよう、プロンプトで指示されている。

- **レベルの基準(基礎ペア)。** 1 = 冷たい/短気、2 = ベースライン(判定の圧倒的多数を占める)、3 = 明確に温かい/入れ込んでいる。レベルはそのターンの状態を読み取った値であり、デルタではない。

判定 JSON の例:

```json
{
  "warmth":   2,
  "trust":    {"grade": 1, "direction": "up"},
  "intrigue": {"grade": 0, "direction": "up"},
  "intimacy": {"grade": 0, "direction": "up"},
  "tension":  {"grade": 2, "direction": "down"},
  "patience": 2,
  "reason": "…"
}
```

**順序尺度を使う理由。** モデルは順序を評価する役割では信頼できるが、較正された算術演算を行う役割では信頼できない。ユーザーが目にする連続的な分布は、離散的な区分からエンジン側の数式によって導出される。4.0 では、ジャッジ側に最後まで残っていた連続出力である0.1刻みの patience の読み取りが廃止された。本番環境で値が上限に張り付いていたためである。

**不正な判定。** 不正な判定は全体が拒否される(`parse_affinity_eval`)。パース不能な JSON、範囲外のグレード、未知の方向、不正なレベルのいずれであっても、すべてのグレードがゼロになり、レベルの読み取りは行われず、`reason` は空になる。そのターンのルールデルタは引き続き反映されるため、ジャッジの失敗によって親密度イベント自体が失われることはない。

救済ルールは次のとおりである。省略された軸や `null` の軸はグレード0として扱う。レベルが省略されている場合や `null` の場合は、保存済みレベルを保持する。引用符付きの整数("2")は救済される。

**バンド化された入力。** ジャッジには、4本のライン軸の現在値が粗いバンド(低/中/高、0.35 / 0.65 で区切る)として提示され、浮動小数点数で渡されることはない。現在の warmth/patience は意図的に注入されない。状態を持たずに絶対値を読み取らせ、アンカリングによるインフレを避けるためである。

**語調の管理。** ジャッジのプロンプトは一人称のキャラクター視点で書かれている。エンジンが管理し、設定では変更できない。`reason` ではシステム用語の使用を禁じている。`reason` は永続化され、後で `[emotional_context]` として再注入されるためである。

### 3.2 書き込みパイプライン(ライン軸のみが対象、基礎ペアは含まない)

```
grade → raw score → tier decay → cross-line penalty → threshold gate → clamp
                                                    → endpoint derivation
```

すべて `grade_turn` 内で、ターン開始前のスナップショットを基に計算され、行ロックの下で適用される。

1. **変換。** 符号付きグレード × ライン単位: `AFFINITY_GRADE_UNIT_BOND` 0.0786(trust/intrigue)、`AFFINITY_GRADE_UNIT_CHEM` 0.0266(intimacy/tension)。負の raw は `AFFINITY_NEG_FACTOR` 1.5 倍される(上昇は遅く、下降は速くなる)。デモセッション(`metadata.is_demo`)では、ジャッジの正の raw を `AFFINITY_DEMO_BOOST` 1.4 倍する。

   この約3倍のユニット差は、実測されたジャッジの採点の非対称性を反映している(tension は約半数のターンでグレード2以上に達する一方、trust は約80%でグレード0になる)。検討できるよう、差を明示している。PDE のルールナッジ(例: ユーザーの長文メッセージで intrigue +0.02)は、減衰前の raw score に加算される。

2. **ティア減衰(正のみ)。** 正の raw に、自ラインのティア係数 `AFFINITY_TIER_DECAY` = 1.0, 0.70, 0.45, 0.25, 0.10(ティア1〜5)を乗じる。0 未満のラインはティア1の係数を使う。負の raw は減衰せず、どのティアでも損失の全量が適用される。

3. **クロスラインペナルティ。** もう一方のラインの高さに応じて、変化にペナルティがかかる。ペナルティ量は、適用されたグレードに比例する。

```
penalty = κ_line × ((y − y₀)⁺ / (1 − y₀))² × (|g| / 4)
  y      = 相手ラインのスコア
  κ_line = AFFINITY_CROSS_PENALTY_RATIO × u_line   (ratio デフォルト 5/6)
  y₀     = AFFINITY_CROSS_PENALTY_START            (デフォルト 0.35)
```

   グレード0にはペナルティがかからない。このパイプラインのペナルティはイベントに対して課され、状態の維持に対して継続的に課されるものではない。ルールナッジを無視すると、この項は因数分解でき、括弧内に `g` も `u` も現れない形になる。そのため、ある位置での増減の符号はグレードが変わっても反転せず、損益分岐点の位置はユニットに依存しない。デフォルト値では、自ラインのティア5だけが実質的な損益分岐点を持つ(相手ライン ≈ 0.800)。それを超えると、どのグレードでも一様にマイナスになる。

4. **閾値ゲート。** 軸ごとに符号付きアキュムレータを持つ。累積値の絶対値が `AFFINITY_DELTA_THRESHOLD`(デフォルト 0 = 毎ターン確定)以上になった時点で確定し、それ以外は `pending_deltas` に蓄積される。

   確定したデルタは 1:1 で適用され、その軸の範囲にクランプされる。そのため負のグレードは軸を 0 未満、ラインの下限まで押し下げることができ、もう一方の軸がラインを 0 以上に保っていてもラインを下げる(冷戦中は、正のデルタが先に半分になる。[生活選択による降格と冷戦中の半減](#生活選択による降格と冷戦中の半減)を参照)。その後、そのターンでジャッジのレベルが読み取られていれば保存済みレベルを上書きし、両エンドポイントをターン後のライン値から再導出する。

### 3.3 時間

ライン軸のドリフトは遅延評価され、`updated_at` からの経過時間に基づいて load 時に計算される。`intrigue` は1日あたり −0.01、`tension` は1日あたり −0.005 で、どちらも 0 で止まる。0 未満の軸は時間では動かず、不在によって深まることも癒えることもない。`trust` と `intimacy` は関係の深い次元を表すため、減衰しない。

基礎ペアの不在減衰は、導出時に乗算で適用される。`AFFINITY_TIME_DECAY_RATE` は 0.02/日、下限の `AFFINITY_TIME_DECAY_FLOOR` は 0.5 である(7日で ×0.86、25日以上で ×0.5)。不在によって**冷めるが、決してゼロにはならない**。長く続いた関係はブーストによって下限を保つ(bond 0.9 で完全に減衰しても patience は ≈ 0.47 になる)。4.0 以前の patience の上方ドリフトは廃止された。

### 3.4 値が変化しないターン

eval がスキップされた場合(`eval_skip_reason`)や失敗した場合(`llm_attempts` / `gateway_errors` が空でない場合)は、保存済みレベルを保持し、現在のライン値と減衰からエンドポイントを再導出する。旧来のルールデルタへのフォールバックは廃止された。[デート](#デート)のターンと、デートを開いた誘いのターンは、`eval_skip_reason = "activity"` のスキップされた eval であり、ルールナッジもゼロになる。

PDE が決めたゴーストターンは `persist_with_event` に到達しない。変化するのは `ghost_streak` / `total_ghosts` / `last_ghost_at` と `updated_at` のみであり、`record_ghost` はすべてゼロの `effective_deltas` を書き込む。軸は動かないが、リセットされた `updated_at` により減衰の時計がゼロから数え直される。オフライン期間中にエンジンが課すゴーストは、これらのいずれも動かさない([ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes) を参照)。[goodwill](#goodwill) によるゴーストは彼女自身の選択であり、PDE のゴーストと同じく `record_ghost` を通る。

### 拒否されたアクション

チャットのターンにはユーザーアクションを付けられる（[api-reference.md](api-reference.md) の `action` フィールド）。PDE ジャッジが返信の前に、ペルソナが受け入れるかどうかを決める。明確な拒否がなければエンジンは受け入れとして扱う。好みのキーと [goodwill](#goodwill) も、ジャッジの前にアクションの結果を決めることがある。

- **受け入れ：** 特別な処理はない。affinity ジャッジはユーザーテキスト中のアクションを見て、通常どおりターンを採点する。
- **拒否：** アクションが触れるラインがそれぞれ 1 段階下がり（`give`・`gift`・`adventure_together`・`commit_crime_together`・`play_with_fire_together`・`fight_together`・`toilet_together`・`smoke_weed_together`・`scuba_dive_together`・`surf_together`・`windsurf_together`・`ski_together`・`disco_together`・`rock_climb_together`・`mushroom_together`・`spar_together`・`hunt_together`・`topless` の `ask_wear`、および屋外の `jog_together`・`hike_together`・`fish_together`・`cycle_together`・`ride_horse_together`・`camp_together`・`farm_together`・`catch_fish_together` は Bond。裸の対応である `streak_together`・`hike_naked_together`・`ski_naked_together`・`ride_horse_naked_together`・`catch_fish_naked_together` と、行為を `name` で指定した `sex_together` は Bond と Chemistry の両方。`quarrel_together` はどちらも下げない。そのほかの身体的なアクションは Chemistry。[what a refusal costs](life-events-needs.md#what-a-refusal-costs) を参照）、下の段階の中で同じ相対位置に着地する。段階 1 のラインは段階 −1 に着地し(`0.10` は `−0.05` になる)、最下段(bond は −3、chemistry は −2)のラインは下限まで下がる。着地点が `0` 以上なら、ラインの 2 軸は同じ係数で縮小され、比率は保たれる。`0` 未満なら 2 軸は同じ量だけ動き、ラインの下限を越える軸は下限で止まって、残りはもう一方の軸から引かれる。着地点は行ロック内でターン前のスナップショットから計算され、そのラインに対するジャッジの採点を置き換える。アクションが触れないラインと warmth / patience のレベルはジャッジに従う。下がったラインの `pending_deltas` はクリアされ、イベント行の `context.tier_drop` にライン名(2 本とも下がった場合は `both`)が記録される。affinity 評価がスキップまたは失敗しても降格は適用される。

  [goodwill](#goodwill) と bond は、この下げ幅の一部を差し引く。ラインは `full + relief × (score − full)` に着地する。`full` は上で述べた 1 段階下の着地点、`relief` は `0.5 × max(goodwill, 0)` で、chemistry ラインに限り bond の段階 3・4・5 で `0.1`・`0.2`・`0.3` を加える。どちらも同じターン前のスナップショットから読むので、bond と chemistry の両方を下げる拒否では、下がる前の bond の段階を読む。goodwill が `0` 以下で bond が段階 2 以下なら、ラインはまる 1 段階下がる。差し引かれるのは最大 `0.8` なので、差し引きが下げ幅を打ち消すことはない。差し引かれた下げ幅は段階をまたがないことがある。その場合ラベルは変わらず、chemistry の降格で終わるはずの親密なイベントも続く([life-events-needs.md](life-events-needs.md#when-chemistry-falls-the-intimate-event-ends)を参照)。`context.tier_drop` はどちらの場合もライン名を記録する。
- **拒否されたチップ：** `tip` はラインを下げない。返信はジャッジの判定に従い、ターンは通常どおり採点される。
- **ソーシャルアクション：** 拒否された `bluff`・`threaten`・`trick` は見抜いたことを意味し、拒否された `challenge`・`bet`・`play_mahjong`・`play_poker`・`challenge_cooking` は受けて立たなかったことを意味する。どれもやはりラインを下げない。ターンは通常どおり採点される。
- **脱衣：** `affinity_scope` が恋愛的に相容れないペアからの `strip` は、ジャッジの判定にかかわらず拒否となり、拒否された身体的アクションと同じく Chemistry を一段下げる。そのようなペアからの `sex_together` も、`ignore_orientation` を指定しない限り同様に拒否となり、拒否された `sex_together` と同じラインを下げる。そのようなペアからの `french_kiss`・`tease`・`lick`・`touch`・`ask_massage`([the passion attribute](life-events-needs.md#the-passion-attribute) を参照)、`ask_strip`、`lingerie` と `sexy_pajamas` の `ask_wear`([asking her to change](life-events-needs.md#asking-her-to-change) を参照)も同様に拒否となり、Chemistry を一段下げる。機械のペルソナへの `toilet_together` も拒否となる。ペアの Chemistry がティア 5 にあるとき、スコープを理由とする上記の拒否は行われない([a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5) を参照)。世界(`setting`)に対応するイベントがないペルソナへの `fight_together`・`cycle_together`・`disco_together`・`view_house_together`・`high_speed_rail_together`・`buy_car_together`([her world](life-events-needs.md#her-world) を参照)も同じく拒否となるが、ラインは下げない。`unclothed` の世界での `ask_wear`・`strip`・`ask_strip`・衣服の `gift` も同じである([a world without clothes](life-events-needs.md#a-world-without-clothes) を参照)。`no_toilets` の世界での `toilet_together`、`no_firearms` の世界での `gun` の `give`、`atlantis` の世界での `knife` または `gun` の `give`、`no_underwear`・`no_outerwear`・`leaf_clothes` の世界でその世界が認めないスタイルの `ask_wear` も同じである([world rules](life-events-needs.md#world-rules) を参照)。ほかの一緒にするアクションには(`shower_together`・`bath_together`・`streak_together`・`skinny_dip_together` なども含め)この規則がない。習慣のロールで断られた `smoke_together`・`drink_together`・`hotpot_together`・`treat_meal`・`treat_milk_tea`・`ask_treat_meal`・`ask_treat_milk_tea`・`cook_together`・`bbq_together`・`seafood_together` も Chemistry を一段下げ、Bond は下げない。`smoke_weed_together` は上のとおり Bond を下げる。
- **生理期：** 生理期のあいだ、上の規則で拒否されなかった `sex_together` と、水の中でする一緒にするアクション(`swim_together`・`scuba_dive_together`・`surf_together`・`windsurf_together`・`hot_spring_together`・`sauna_together`・`shower_together`・`bath_together`・`skinny_dip_together`・`free_dive_together`・`surf_naked_together`・`hot_spring_naked_together`)は、3 回に 2 回、ジャッジの前にロールで拒否となり([her cycle](life-events-needs.md#her-cycle) を参照)、ラインは下げない。残りの 1 回は通常どおりジャッジが決める。
- **進行中の親密なイベント：** イベントの開始後にユーザーが行ったことで Chemistry のティアが下がると、拒否されたアクションによる降格と、受け入れられた別れ話の代償も含め、進行中の `showering_together`・`bathing_together`・`streaking_together`・`skinny_dipping_together`・`free_diving_together`・`naked_surfing_together`・`naked_horse_riding_together`・`naked_yoga_together`・`naked_hiking_together`・`naked_skiing_together`・`naked_hot_spring_together`・`naked_dancing_together`・`naked_massaging_together`・`naked_catching_fish_together`・`having_sex_together` はその場で終わる([life-events-needs.md](life-events-needs.md#when-chemistry-falls-the-intimate-event-ends) を参照)。ティア1とティア −1 の間の移動は下降に数えず、ティア −2 への下降は数える。
- **プロポーズと別れ話：** 断られた `propose` や `break_up` はラインを下げず、ターンは通常どおり採点される。関係ステータスが `dating`・`fwb`・`situationship` 以外のときの `propose` と、別れられないステータスのときの `break_up` は、ジャッジの前に同じく拒否となる。回答されたものは[関係ステータス](#6-関係ステータス)を動かし、受け入れられた `break_up` はさらに Chemistry をティア −1 に着地させる([別れ話の代償](#別れ話の代償)を参照)。
- **ギフト：** 受け取られると、キャラクターの持ち物かワードローブにも加わる。断られると何も加わらず、断られた `give` と同じく Bond が一段下がる。
- **デート：** 断られた `date` の誘いはラインを下げず、ターンは通常どおり採点される。受け入れられた誘いは採点されない。その誘いがデートを開き、デートは精算時に一度だけ評価される([下記](#デート)を参照)。

例：chemistry `0.80`（段階 4 の 64% の位置）は段階 3 の 64% の位置、約 `0.524` に着地する。

### 生活選択による降格と冷戦中の半減

彼女がユーザーに生活選択を切り出すと、答えによっては関係に代償が生じる([生活選択](life-events-needs.md#life-choices)を参照)。ここにチャットのターンはなく、ジャッジも動かない。

- **降格。** この形でラインを下げるのは decline だけであり、どのラインを下げるかは種別による。

  | 種別 | accept | decline |
  |---|---|---|
  | `confess` | 降格なし | chemistry |
  | `partner_up` | 降格なし | 降格なし |
  | `propose` | 降格なし | bond と chemistry |
  | `break_up` | この形の降格はない。ステータスの書き込みの中で chemistry がティア −1 に着地する([別れ話の代償](#別れ話の代償)を参照) | 降格なし |
  | `sleep_together` | 降格なし | chemistry |
  | `fall_asleep_together` | 降格なし | chemistry |
  | `bathe_together` | 降格なし | chemistry |
  | `travel_together` | 降格なし | 降格なし |
  | `formal_dinner` | 降格なし | 降格なし |
  | `eat_together` | 降格なし | 降格なし |
  | `bail_out` | 降格なし | 降格なし |

  名前の挙がったラインは、拒否されたアクションと同じ着地規則で 1 段階下がる。下の段階の中で同じ相対位置に着地し、段階 1 のラインは段階 −1 に、最下段のラインは下限に着地する。2 軸の動き方は拒否されたアクションと同じである。goodwill と bond はこの下げ幅から何も差し引かない。そのラインの `pending_deltas` はクリアされ、名前の挙がらないラインは軸も残高もそのままである。時間減衰とエンドポイント再計算(デプロイの affinity チューニングを使う)を済ませたスナップショットから、行ロック内で、選択を解決するトランザクションの中で計算されるため、解決がロールバックされれば降格も残らない。言葉で打った答え(`ignored`)と期限切れは、どの種別でもラインを下げない。
- **そのイベント行。** 降格ごとに、ターンではない専用の `event_type`、`life_choice` の 1 行が書かれる。降格が生の変化のすべてなので、`deltas` と `effective_deltas` は同じ値を持つ。`label_changes`、`effective_line_deltas`、前後 2 つの状態スナップショットがティアの移動を記録する。`context` には `life_choice`(`accept` | `decline`)と `choice_id` が入る。accept でラインが下がることはないため、行が持つのは `decline` であり、`accept` が現れるのは廃止された `ask_for_space` の保存済みの行だけである。この行に `user_message_id` はない。ターンごとの delta ルート `GET /bff/v1/comp/affinity/{session_id}/event` は `time_decay` と同様にこの行を返さず、ジャッジが採点したターンとしても数えられない。回答がステータスを動かした場合は、別に `relationship` の行が書かれる([イベント行](#イベント行companion_affinity_events)を参照)。
- **冷戦中の半減。** セッションの[冷戦](#63-冷戦)が続いている間、4 つのライン軸で確定した正のデルタはすべて、適用前に半分になる。ジャッジが採点したターンにも、デートの精算にも適用される。負のデルタは全額適用され、`warmth` と `patience` は従来どおりターン後のライン値から再導出される。削られた分は失われ、ゲートの残高には積まれない。冷戦が始まった時点では何も下がらない。フラグはセッションの親密度の行に保存された値を読み、読み取りに失敗した場合は通常の速度で確定する。半減したターンのイベント行は `context.growth_scale`(`0.5`)を持ち、通常の速度ではこのキーは付かず、`effective_deltas` には半分になった値が出る。

### デート

[デート](activities.md)は精算時に一度だけ評価され、その判定は誘いが送られたセッションへの 1 回の書き込みとして親密度に届く。デート中のターンもそのセッションの行に、スキップされた eval として書かれる(§3.4)。デート中に拒否されたアクションは、従来どおりラインを下げる。

- **重み付きの判定。** アクティビティジャッジは、ターンごとの判定と同じ形の判定を 1 つ返す。ライン軸ごとのグレードと、エンドポイントごとのレベルである。この判定は書き込みパイプラインを 1 回だけ通る(`grade_weighted`)。時間減衰後の保存状態から始まり、ルールナッジはなく、`weight` ターン分の重みを持つ。

  ```
  weight = min(turns, cap) × AFFINITY_ACTIVITY_TURN_SHARE
  ```

  `turns` はデート中の実質的なターン数、`cap` はデートの長さに応じて `AFFINITY_ACTIVITY_TURN_CAP_SHORT` または `AFFINITY_ACTIVITY_TURN_CAP_MID` である(§10)。各軸の生スコア、実スコア、査定されたクロスラインペナルティは、閾値ゲートの前に `weight` 倍される。ティア減衰、`AFFINITY_NEG_FACTOR`、デモブースト、クランプ、冷戦中の半減はターンと同じく適用される。判定がパースできた場合はレベルが保存済みレベルを上書きし、両エンドポイントが再導出される。
- **1 段階の上限。** その後、各ラインは書き込み前の位置から最大 1 段階しか動かない。上へは上の段階の中の同じ相対位置まで(拒否されたアクションの着地規則の鏡像)、下へは下の段階の中の同じ相対位置までである。上限を超えたラインは、2 軸がそれぞれのデルタに沿って同じ比率で引き戻され、ちょうど上限に着地する。0 をまたぐ 1 段階は段階 1 と段階 −1 の間である。最下段のラインは下限まで下がることがあり、段階 5 のラインはクランプで抑えられる。上限で削られた分は失われ、そのラインの `pending_deltas` はクリアされる。
- **そのイベント行。** ターンではない `event_type`、`activity` の 1 行で、`user_message_id` はない。`context` には通常の監査キーに加えて、`activity_id`、`turns`、`weight`、ジャッジの `reason`、`capped`(上限で抑えられたライン。なければ付かない)が入る。delta ルートはこの行を返さず、生活選択のトリガーではジャッジが採点したターンとして数えられず、その `reason` は `[emotional_context]` に入らない。

## 4. 基礎ペア導出の詳細(定数とその根拠)

すべての定数には根拠があり、恣意的に決めたものではない。

- ピボット 0.35 = ティア2の上限(同じ定数)。相手ラインがティア3に入った瞬間、ブーストがプラスに転じる。0.35/0.65 は、ジャッジの入力バンドと patience バンドの区切りでもある。

- B(1) = 1.5 により ⅔ × 1.5 = 1.0 となる。レベルと相手ラインがともに最大なら、ちょうど上限に達する。これはコード定数であり、調整パラメータではない(構造上の制約)。

- 下限 φ = 0.2(`AFFINITY_FLOOR_RATIO`)。レベル1の判定は、0 ではなく φ・相手ラインとして解釈される。深い関係が一時的に冷めても、残り火は残る(相手ライン 0.9 のとき 0.18)。見知らぬ相手なら ~0 になる。φ・x ≤ 0.2 < 0.244 = ⅓・B(0) であるため、この下限はレベル1にしか作用しない。

decay = 1、相手ラインが 0 以上のときの到達可能値: レベル1 → [0.0, 0.2]（相手ラインに対して連続）、レベル2 → [0.244, 0.5]、レベル3 → [0.487, 1.0]。レベルによってバンドが決まり、相手ラインによってそのバンド内の位置が決まる。相手ラインが 0 未満なら、同じブーストによってさらに減衰する。レベル1 は 0 になり(φ・相手ラインは負で、選ばれることはない)、レベル2 と 3 は、chemistry が下限のとき `warmth` が 0.154 / 0.308、bond が下限のとき `patience` が 0.085 / 0.169 になる。

ターンごとのデルタも引き続き存在する。`effective_deltas.warmth` / `.patience` は、そのターン前後の導出結果の after − before であり、減衰適用後のスナップショットを基準に測定される(不在による差分が、そのターンの成果として計上されることはない)。

## 5. ティアとラベル

ティア番号に 0 はなく、0 のラインはティア1にある。0 以上では各ラインに5段階のティアがあり、上位ほどスコア範囲の幅が広がるが、最上位だけは狭くなる。0 未満の区切りはそれと対称で、bond に3段階、chemistry に2段階ある。

| Tier | Score range | Gap |
|------|-----------|-----|
| −3 | [−0.62, −0.35) | 0.27 |
| −2 | [−0.35, −0.15) | 0.20 |
| −1 | [−0.15, 0.00) | 0.15 |
| 1 | [0.00, 0.15) | 0.15 |
| 2 | [0.15, 0.35) | 0.20 |
| 3 | [0.35, 0.62) | 0.27 |
| 4 | [0.62, 0.90) | 0.28 |
| 5 | [0.90, 1.00] | 0.10 |

ラインの下限が最下段を閉じる。bond の −0.62 はティア −3 に、chemistry の −0.35 はティア −2 に入るため、chemistry がティア −3 になることはない。

スコアはそのまま提供される(表示用カーブは適用されない)。序盤は進みやすく、終盤ほど進みにくくなるのは、実際の値の変化によるものである。書き込み時のティア減衰が、自ラインのティアに応じて正の伸びを減衰させるためである。

ラベル表(独立した2セット、snake_case でシリアライズ):

Bond: `hatred`(ティア −3) / `dislike`(ティア −2) / `acquaintance`(ティア −1 と 1) / `friend` / `close_friend` / `confidant` / `soulmate`

Chemistry: `resentment`(ティア −2) / `spark`(ティア −1 と 1) / `flirtation` / `crush` / `lover` / `beloved`

0 未満の3つのラベルは 恨(`hatred`)、讨厌(`dislike`)、怨(`resentment`)である。ティア −1 には固有の名前がない。緩衝帯であり、ペアについて語るものはすべてティア1として読む。

ティア番号は符号付きで永続化される(`bond_tier` / `chem_tier` カラム)。これにより、SQL 側の利用者も正式なティアを直接取得できる。閾値は一か所にのみ定義されている(`signed_tier` と、それが `tier_index` と共有するゼロ以上の部分)。ティアを追加するには、そこの変更とバックフィルが必要になる。保存され提供されるのは符号付きのティアである。ティア番号で分岐する読み取り先(「ティア N 以上」のゲート、ティア減衰、intimacy rung、リコールゲートなど)は、ティア1未満をすべてティア1として読む(`tier_index`)。

ターンごとのラベルの遷移は、イベント行の `label_changes` JSONB に記録される(`{bond: {from, to}, chemistry: {from, to}}`、どちらのラベルも変化しなかった場合は NULL)。ティア1とティア −1 の間の移動はラベルが変わらないため何も書かれず、`state_after` の符号付きティアに現れる。

## 6. 関係ステータス

2本のラインが示すのはペアの近さであり、互いに何であるかではない。その上に2つのものが重なる。どちらも6軸、ティア、書き込みパイプラインには影響しない。例外は1つ、受け入れられた別れ話である([別れ話の代償](#別れ話の代償)を参照)。

- **関係ステータス**: ペアが互いに何であると決めたか。セッションごとに保存され、回答された申し出だけが動かす。どのステータスの上にも**冷戦**が重なりうる。
- **合成関係**: ペアの bond ティア × chemistry ティアに付けた名前。導出されるだけで保存されず、読むのは彼女のプロンプトだけである。ステータスが `ex` のあいだ、名前は[元恋人の関係](#元恋人の関係)から取る。

### 6.1 ステータス

ステータスは8つあり、セッションごとに1つ。中国語の表記は、ジャッジの `[关系]` 行がそのまま読む文字列である(`none` はこの行に書かれない)。プロンプトのステータス行も、性別で変わる2つの呼称を除いてこれを使う([§6.6](#66-relationship)参照)。

| ステータス | 表記 | 別れられる |
|---|---|---|
| `none` | 未确定 | いいえ |
| `dating` | 伴侣 | はい |
| `partner` | 伙伴 | はい |
| `peer` | 同事 | いいえ |
| `fwb` | 床伴 | はい |
| `situationship` | 同事，私下在交往 | はい |
| `engaged` | 已订婚 | はい |
| `ex` | 前任 | いいえ |

どのセッションも `none` から始まり、一度離れると戻らない。最上位のステータスは `engaged` である。*別れられる*ステータスとは、別れ話で終わらせられるステータスを指す。

### 6.2 遷移

ステータスを動かすのは4つの申し出だけである。彼女の `confess` と `partner_up`、そして彼女もユーザーも持ち出せる `propose` と `break_up`([生活選択](life-events-needs.md#the-romantic-choices)、[ユーザーのアクション](api-reference.md#post-compchatsession_idmessagestream)を参照)。

| 元のステータス | 起きたこと | 新しいステータス |
|---|---|---|
| `none`、`ex` | `confess` が受け入れられた | `dating` |
| `partner` | `confess` が受け入れられた | `fwb` |
| `peer` | `confess` が受け入れられた | `situationship` |
| `none`、`ex`、`peer` | `partner_up` が受け入れられた | `partner` |
| `none`、`ex`、`peer` | `partner_up` が断られた | `peer` |
| `dating`、`fwb`、`situationship` | `propose` が受け入れられた | `engaged` |
| 別れられるステータス | `break_up` が受け入れられた | `ex`。冷戦は終わり、chemistry はティア −1 に着地する |
| 別れられるステータス | `break_up` が断られた | 変わらない。冷戦中でなければ冷戦が始まる |

断られた `confess` や `propose` はステータスを変えない。各申し出は、その行にあるステータスからしか持ち出されない。ほかのステータスでは彼女は持ち出さず、ユーザーの `propose` や `break_up` はジャッジの前に拒否され、何も起きない。一度到達したステータスは、呼び出し側の scope が変わっても取り消されない。

変更は、申し出を解決するトランザクションの中で、親密度の行ロックの下で書かれる。彼女の申し出は生活選択ルートで回答されたときに書かれ、ステータスがその種別を持ち出さないものに変わっていれば、ルートは `409` を返して何も書かない。ユーザーのアクションは、その回答が保存されるときに、そのターンのセッションに書かれる(デート中は誘いを送ったセッション)。ステータスか冷戦が変わるたびに、`relationship` イベント行が1行書かれる([イベント行](#イベント行companion_affinity_events)を参照)。

### 別れ話の代償

受け入れられた別れ話は、ステータスを別れられるものから `ex` に動かし、同じ書き込みの中で chemistry ラインをティア −1 に着地させる。ステータスの変更のうちラインを動かすのはこれだけである。彼女の `break_up` をユーザーが受け入れた場合も、ユーザーの `break_up` をジャッジが受け入れた場合も同じで、ジャッジが失敗したターンも含む。

- **Chemistry。** chemistry スコアが `0` 以上なら、`intimacy` と `tension` はどちらも `−0.075`(ティア −1 の中央)になる。すでに `0` 未満のスコアはそのままで、別れ話がそれを引き上げることはない。
- **変わらないもの。** Bond と、基礎ペアに対するジャッジの2つのレベル(`warmth_grade`、`patience_grade`)。`warmth` と `patience` は通常どおりラインから再導出されるため、`warmth` は chemistry に従って下がる。
- **ゲートの残高。** chemistry の `pending_deltas` は、降格のときと同じくクリアされる。bond の分は残る。
- **減衰が先。** 時間減衰とエンドポイント再計算は、生活選択の降格と同じく `state_before` のスナップショットより前に行われるため、記録される数値は別れ話の分だけである。
- **そのイベント行。** `ex` への移動を記録する `relationship` 行が代償を持つ。同じ値の `deltas` と `effective_deltas`(ジャッジは動いていない)、`effective_line_deltas`、`label_changes`、前後2つの状態スナップショットである([イベント行](#イベント行companion_affinity_events)を参照)。2行目は書かれない。chemistry がすでに `0` 未満だった別れ話も同じ行を書くが、chemistry のデルタはない。
- **ジャーナル。** 下降で下回ったラベルの `tier_reached` 行のうち、24 時間以内のものは、どの下降でもそうであるように取り消される。
- **進行中の親密なイベント**は、chemistry のティアが実際に下がったときに終わる([拒否されたアクション](#拒否されたアクション)を参照)。ティア1にあったラインや `0` 未満のラインは、下がったことにならない。
- **BYOC。** そこではステータスが動かないため、何も下がらない。

ティアを読む箇所はどこもティア −1 をティア1として読むので、別れ話の後は chemistry のゲート、ラダー、ラベルのすべてが最下段を読む。`ex` からの彼女の `confess` は、従来どおり chemistry がリードしてティア3以上にあることを要する([the romantic choices](life-events-needs.md#the-romantic-choices) を参照)。`dating` に戻るには、その道のりをすべて登り直すことになる。`partner` の別れ話も同じ代償を払い、chemistry がもともとティア1にあったペアも同じである。断られた別れ話はラインを動かさない。

### 6.3 冷戦

冷戦はステータスに重なるフラグ(`cold_war_since`)である。冷戦が終わると、下にあったステータスがそのまま現れる。

- **始まる**のは、ジャッジが採点した 1:1 テキストターンの後、ストリークの起点以降の採点済みターンのうち、最新3つがすべてジャッジの最低の忍耐レベルであるか、最新7つのうち5つ以上がそうであるときである。別れ話が断られたときにも始まる。ティアの差、相性、ステータスは読まない。
- **終わる**のは、起点以降の最新3つの採点済みターン(カードの `avoidant` が `true` のペルソナは4つ、`false` のペルソナは2つ。[her attachment](life-events-needs.md#her-attachment) を参照)の忍耐レベルがすべて最低より上のとき、および別れ話が受け入れられたときである。
- **読むレベル**はジャッジ自身のもの(`patience_grade`、`1..=3`、各採点済みターンの `state_after` から。スナップショットにない古いターンは `2` として読む)であり、導出された `patience` ではない。後者はレベルに bond ラインのブーストを掛けた値なので、bond が低いと最上位のレベルでも `0.5` に届かず、それに閾値を置くと、新しい関係を冷戦に閉じ込めたままにしかねない。
- **起点**は、セッションの最新の生活選択(申し出、回答)と最新の `relationship` イベントのうち遅いほうである。冷戦の開始と終了、ステータスの変更のたびに、新しいストリークが始まる。
- **冷戦中**も彼女は返信するが、冷たい。`[relationship]` がそれを伝える。[`tones.mean`](model-config.md#tones--chat-tones-chat-task-only) が 0 より大きいとき、ユーザーアクションを伴わないテキストターンは `mean` トーンで書かれる。4つのライン軸で確定した正のデルタはすべて半分になる([上記](#生活選択による降格と冷戦中の半減)を参照)。温かい申し出(`confess`、`partner_up`、`propose`、一緒に寝ようという誘い、`bathe_together`、`travel_together`、`formal_dinner`、`eat_together`)は持ち出さず、別れられるステータスなら別れ話を持ち出すことがある。
- **彼女は口に出す。** ストリークで冷戦が始まると、選択の行を伴わないプロアクティブなメッセージを1通送る。エンジンのデフォルトの scope で生成され、`metadata.proactive = 'cold_war'` である。フラグが先に確定するため、生成が失敗したり空だったりしても冷戦は続き、彼女は何も言わない。断られた別れ話で始まった冷戦には専用のメッセージはなく、冷戦が終わってもメッセージは書かれない。

冷戦があるのは genome ペルソナの 1:1 テキストセッションだけである。保留中の申し出や進行中のデートは冷戦を止めない。規則とステージキューは [life-events-needs.md](life-events-needs.md#the-cold-war) にある。

### 6.4 BYOC セッション

[BYOC](byoc.md) セッションはステータスの外にある。常に `none` で、冷戦もない。彼女の申し出はそこでは発火せず、ユーザーの `propose` はほかのアクションと同じくジャッジに渡り何も動かさず、ユーザーの `break_up` はジャッジの前に拒否されて何も起きない。

### 6.5 合成関係

ペアの2つのティアに付けた名前で、セルごとに1つである。両ラインともティア −1 はティア1として読み、`(1, 1)` のセルは `null` である。名前はプロンプト内の実際の文字列でありそのまま引用する。キーは API が返す値である。

| bond \ chemistry | −2 | 1(と −1) | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|---|
| **−3** | 怨偶 `estranged_couple` | 宿敌 `arch_enemies` | 危情宿敌 `dangerous_rivals` | 情蛊宿敌 `love_hexed_enemies` | 孽侣 `tormented_lovers` | 生死冤家 `life_and_death_foes` |
| **−2** | 嫌怨之交 `rift_marred_pair` | 话不投机之人 `incompatible_company` | 打情骂俏之人 `bantering_mock_foes` | 天生克星 `fated_nemeses` | 欢喜冤家 `bickering_sweethearts` | 老冤家 `lifelong_exasperating_loves` |
| **1**(と −1) | 一面之怨 `one_meeting_grudge` | なし | 眉来眼去的人 `flirtatious_stranger` | 让你上头的陌生人 `heady_stranger` | 露水情人 `fling` | 一见倾心的人 `love_at_first_sight` |
| **2** | 薄怨之友 `piqued_friends` | 普通朋友 `casual_friend` | 暧昧搭子 `flirtatious_buddy` | 心头好 `cherished_crush` | 干柴烈火之人 `fast_burning_lover` | 神魂颠倒之人 `dizzying_blind_love` |
| **3** | 怀怨故交 `resentful_close_friends` | 死党 `best_buddy` | 友达以上 `more_than_friends` | 恋人未满 `almost_lovers` | 两情相悦的人 `fond_close_sweetheart` | 难分难舍的人 `inseparable` |
| **4** | 耿耿于怀的知己 `brooding_confidants` | 知音 `kindred_spirit` | 心照不宣的知己 `knowing_confidant` | 暗生情愫的知己 `smitten_confidant` | 知心爱人 `heart_lover` | 挚爱 `beloved` |
| **5** | 意难平的灵魂至交 `aching_kindred_souls` | 莫逆之交 `lifelong_kindred_spirit` | 动了心的灵魂之交 `stirred_kindred` | 柏拉图式的爱人 `platonic_love` | 灵犀恋人 `destined_lover` | 命中注定的人 `destined` |

ステータスの語(伴侣、伙伴、同事、前任、未婚、床伴)を使う名前はない。合成関係は何のゲートにもならない。イベント、生活選択、アクションのどれも読まない。

- **プロンプトでは**、そのターンの `affinity_scope` が恋愛的に相容れないペアは、chemistry にかかわらず chemistry 1 の列の名前を取る(宿敌、话不投机之人、普通朋友、死党、知音、莫逆之交。bond ティア1ではなし)。0 未満の chemistry はそこで名指されないが、0 未満の bond は名指される。
- **API では**、`composed_relation` は実際のティアのセルのキーであり、相性は適用しない。スナップショットは scope を持たず、ペアを相容れるとしたかどうかは呼び出し側が知っている。

### 元恋人の関係

ステータスが `ex` のあいだ、ペアの名前は合成関係ではなく専用の表から取る。行は bond ティアを3つの帯に、列は chemistry ティアを4つの帯に分けたもので、両ラインともティア −1 はティア1として読み、どのセルにも名前がある。名前はプロンプト内の実際の文字列でありそのまま引用する。キーは API が返す値である。

| bond \ chemistry | −2 | 1(と −1) | 2–3 | 4–5 |
|---|---|---|---|---|
| **−3、−2** | 恩断义绝之人 `severed_ex` | 形同陌路之人 `estranged_ex` | 孽缘未了之人 `ill_fated_ex` | 相爱相杀的旧人 `love_hate_ex` |
| **1、2**(と −1) | 不欢而散的旧人 `bitter_ex` | 一别两宽的故人 `parted_ex` | 藕断丝连的旧人 `lingering_ex` | 旧情复燃的人 `rekindled_ex` |
| **3、4、5** | 剪不断理还乱的故人 `entangled_ex` | 好聚好散的老友 `amicable_ex` | 余情未了的故人 `tender_ex` | 只差破镜重圆的人 `mending_ex` |

ステータスの語を使う名前はなく、合成関係と同じく、元恋人の関係も何のゲートにもならない。ほかのステータスはすべて合成関係を読む。

- **プロンプトでは**、`[relationship]` ブロックの合成関係の行が、ステータス行 `你是用户的前任` の後に元恋人の関係の名前を持つ。そのターンの `affinity_scope` が恋愛的に相容れないペアは、chemistry にかかわらず chemistry 1 の列の名前を取る(形同陌路之人、一别两宽的故人、好聚好散的老友)。ジャッジの `[关系]` 行は 前任 のままで、名前を読まない。
- **API では**、`relationship_status` が `ex` のあいだ、`composed_relation` は元恋人の関係のキーになる。保存された2つの符号付きティアから取り、そこでは `null` にならない。相性は適用しない。

### 6.6 `[relationship]`

テキストチャットのプロンプトの `[relationship]` ブロックは、ユーザーが彼女にとって誰であるかを最大4行で伝える。各行は伝えることがあるときだけ現れる。

```
[relationship]
你是用户的未婚妻
论感情，你们现在是知心爱人
你们正在冷战
```

別れた直後の元恋人の場合:

```
[relationship]
你是用户的前任
论感情，你们现在是一别两宽的故人
你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定
```

- **ステータス行**(ステータスが `none` でないとき): `你是用户的{呼称}`。`dating` は 女朋友 か 男朋友、`engaged` は 未婚妻 か 未婚夫 になり、ペルソナの `art_metadata.gender`(`female` / `male`。それ以外の値やないときは 伴侣 と 订婚对象)で決まる。ほかのステータスは上表の表記を読む。
- **合成関係の行**(合成関係があるとき。相容れないペアは chemistry 1 の列の名前): ステータス行の後では `论感情，你们现在是{名前}`、ステータス行がなければ `你是用户的{名前}`。ただしステータス行がなく、そのセルのどちらかのラインがティア −2 以下なら `你和用户目前的关系是{名前}`。ステータスが `ex` のあいだ、名前は[元恋人の関係](#元恋人の関係)であり、どのセルにもあるので、元恋人には必ずこの行がある。
- **接し方の行**(ステータスが `ex` のときだけ): 元恋人にどう接するかを伝える。`你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定`。
- **冷戦の行**(冷戦中): `你们正在冷战`。

どの行もないとき、ブロックは基礎ペアの象限の名詞になり([§2.1](#21-基礎ペア--warmth-と-patience)参照)、象限の scope ゲートに従う。これらの行はペアについての確定した結論であり、返信を左右する軸ではないため、`affinity_scope` の個々の軸ではゲートされない。親密度の行がないときか scope が空のときにだけ、ブロックは省略される。グループチャットの発言者のプロンプトにも同じブロックが入り、そのメンバーの 1:1 セッションから読み取る。このブロックを持つプロンプトはどれも、元恋人の行を一緒に持つ。1:1 の返信、グループチャットの発言者のターン、彼女が自分から送るメッセージ、そしてこのブロックを描画するトーン別のプロンプトである。音声のプロンプトとグループチャットのディレクターはステータスを読まず、ティアラベルの行を使い続ける。

## Goodwill

goodwill は、彼女がユーザーという人をどう見ているかである。相手が自分をどう扱うかから読み取った、その人柄の評価である。2本のラインはペアがどこまで来たかを表すが、goodwill はそれとも関係ステータスとも別に立つ。関係ごと(つまりセッションごと、6軸と同じ)に1つ持ち、ペルソナはそれぞれ同じユーザーについて自分の見方を持つ。値は `−1..=1` で、`0` から始まる。専用のジャッジはなく、affinity ジャッジのエンドポイントレベルが動かす。変えるのは確率だけであり、どのプロンプトにも、どのコンポーザー入力にも、返信の文面にも入らない。

### goodwill の動き方

確定した親密度評価のたびに、そのターンでジャッジが読んだエンドポイントレベルで動く。

```
step = 0
warmth レベル == 3 なら:   step += 0.01      (STEP_UP)
patience レベル == 1 なら: step -= 0.05      (STEP_DOWN)
goodwill = clamp(goodwill + step, −1, 1)
```

- 冷たい、あるいは気分を害したターン 1 回は、温かいターン 5 回分に相当する。最も多い判定であるレベル 2 は何も動かさず、warmth 1 と patience 3 も動かさない。
- 読むのはジャッジのレベルであり、導出された `warmth` / `patience` ではない。導出値は goodwill が切り離されるべき2本のラインを含み、ほとんどのターンの判定であるレベル 2 では導出 patience が最大でも `0.5` なので、そこで切ると普通の会話だけで下がり続けるからである。
- ジャッジが省いたレベルは何も動かさない。スキップまたは失敗した評価も動かさず、デート中のターンもそうである。
- [デートの精算](#デート)は1ステップで、アクティビティジャッジのレベルを使う。
- それ以外は何も動かさない。時間減衰はなく、ステータスが変わってもリセットされない。拒否されたアクションの降格、生活選択の降格、別れ話の代償、ゴーストも動かさない。拒否されたアクションを含むターンも、ジャッジが採点したレベルで1ステップ動く。

このステップはターンの各軸と同じ行ロック内の書き込みで行われる(`write_graded`。`persist_with_event` とデートの精算が共有する)。

### goodwill が変えるもの

4つのロールがある。いずれもエンジンがジャッジの前に引く `[0, 1)` の一様乱数で、互いに独立しており、ターン開始時の goodwill(`g`)を読む。`g = 0` ではどれも作用しない。1:1 のチャットターンでだけ引かれ、グループ、音声、彼女が自分から送るメッセージ、彼女の生活選択では引かれない。

| | いつ | 確率 | 結果 |
|---|---|---|---|
| アクションを受け入れる | `g > 0`。規則が拒否せず、[好みのロール](life-events-needs.md#what-she-loves-and-dislikes)もジャッジに任せたアクション | `0.3 × g`(`ACCEPT_SCALE`) | ジャッジの前に受け入れ |
| アクションを断る | `g < 0`。同じアクション | `0.3 × (−g)`(`REFUSE_SCALE`) | ジャッジの前に拒否 |
| オフライン中に返信する | `g > 0`。彼女のフォアグラウンドのイベントがオフラインで、ゴーストのスイッチがオンのときのテキストターン(アクションなし、強制画像なし) | `0.5 × g`(`OFFLINE_REPLY_SCALE`) | オフラインのゴーストを飛ばし、通常のターンとして進む |
| ゴースト | `g < 0`。ゴーストのスイッチがオンで、デート中ではなく、彼女が返信を負っておらず、ハードセーフティの保護が許すテキストターン | `0.3 × (−g)`(`GHOST_SCALE`) | ジャッジを通さずにゴースト |

- **アクション。** ジャッジに届くアクションはすべてロールを引く。一緒にするアクションもジェスチャーも、`bluff`・`threaten`・`trick`(受け入れ＝彼女がだまされる)も、相性のゲートを通った後の passion 系アクションも、`date` の誘いも含む。`break_up` と `propose` は引かず、ジャッジだけが決める。決まった結果は好みのロールの結果に合流する。ジャッジの `[用户动作]` 行は `，这次你会答应` か `，这次你不会答应` で終わり、ジャッジがどう答えても実効の応答はそのまま保たれる。拒否の代償は、そのアクションが断られたときの代償である([拒否されたアクション](#拒否されたアクション)を参照)。affinity ジャッジはそのターンも採点するので、そのレベルはほかのターンと同じく goodwill を動かす。
- **上乗せのあるターン。** 2 種類のアクションターンでは、正の goodwill が受け入れに 2 倍、つまり `0.6 × g`(`LIFTED_ACCEPT_SCALE`)で効く。ひとつは `fkk` が実際にそのペアの服を脱がせるターン([together-action groups](life-events-needs.md#together-action-groups)を参照)、もうひとつは恋愛的に相容れるペアからの `protection: false` の `sex_together` である([the passion group](life-events-needs.md#the-passion-group)を参照)。後者では goodwill の正負にかかわらず bond の分が加わる。bond の段階 3・4・5 で `0.1`・`0.2`・`0.3` であり、goodwill が `1` で bond が段階 5 なら、このロールまで届いた依頼は 10 回に 9 回受け入れられる。goodwill が `0` 未満で bond の分があるときは、1 回のロールで両方が決まる。bond の分より下なら受け入れ、その上の `0.3 × (−g)` の幅なら拒否である。そのペアに何も変えない `fkk`(naturism のアクション、相容れないペアが頼んだ半脱ぎの種類、あらゆる `sex_together`)は上乗せにならず、相容れないペアが `ignore_orientation` を付けて送った `sex_together` も上乗せにならない。1 ターンの上乗せは 1 回だけである。
- **`protection: false` に対するカードの拒否。** 同じ依頼では、正の goodwill と段階 4・5 の bond が、処女またはリスクを嫌うペルソナに対して好みのロールが拒否を出す確率を下げる([the passion group](life-events-needs.md#the-passion-group)を参照)。
- **拒否の代償。** 正の goodwill は、拒否されたアクションの下げ幅を最大で半分まで差し引く([拒否されたアクション](#拒否されたアクション)を参照)。
- **オフライン。** オフラインのゴーストを飛ばしたターンは、通常どおりジャッジと返信を通り、返信自体がゴーストになることもある。彼女のオフラインのイベントはコンテキストに残るので、忙しい人として返信する([offline kinds](life-events-needs.md#offline-kinds)を参照)。
- **ゴースト。** 彼女が返信を負うターンではロールを引かない。保留中の申し出に答えるターン、オフラインの一時期・距離を置いた期間の終わり・誤報・終わったばかりのデートについて話すはずのターン、そして goodwill がオフラインのゴーストを飛ばしたばかりのターンである。このゴーストは彼女自身の選択なので、PDE のゴーストと同じく扱われる。ユーザーの行はゴースト済みかつ既読になり、`record_ghost` がそれを数える(`ghost_streak`、`total_ghosts`、`last_ghost_at`)。そのため、ハードセーフティの保護はこのゴーストにも、その後の PDE 自身のゴーストにも効く([ghost-mechanics.md](ghost-mechanics.md#ghosting-on-goodwill)を参照)。

ジャッジが goodwill を見ることはなく、知るのはロールが決めた結果だけである。決定の監査には記録される(`companion_decision_events.inputs.goodwill`。ロールがそのターンに作用した場合は `goodwill_roll`: `accept`、`refuse`、`offline_reply`。アクションのロールが上乗せ付きで引かれたターンには `accept_chance`(そのロールが受け入れる確率)、好みのロールが和らげられて引かれたターンには `refuse_chance`(そのロールが拒否する確率)がある)。8つの定数は `eros-engine-core/src/goodwill.rs` にあり、調整パラメータではない。

## 7. 親密度の読み取り先(利用先マップ)

親密度の値を実際に読み取る先は、次のとおりである。

- `[relationship]` — ステータス行、2つのティアの合成関係(ステータスが `ex` のあいだは元恋人の関係)、元恋人への接し方の行、冷戦の行を使い、どれも伝えることがないときは基礎ペアの象限を使う([§6.6](#66-relationship)参照)。

- `[mood]` — 軸ごとの閾値ゲートを使う(cold 禁止と warm 解禁)。

- `[feelings]` — 親密度の行に保存された、LLM が書いた感情節を使う(`feeling_clause`、変化があったターンと、拒否されたアクションでティアが下がったターンで書き換えられる)。

- `[reply_length]` — スコープ複合値 `length_score` によって選ばれる3段階の固定上限を使う(閾値 0.25 / 0.55)。

- ターンごとのダイス(`TurnNudges`)の veto 判定 — `[mood]` と同じ cold 下限を使う(warmth ≤ 0.2 / trust < 0.3 / intrigue < 0.3)。

- PDE ジャッジのコンテキスト — intimacy rung(`max(bond, chemistry)` 上の 1..=3 の画像ゲート、rung3 は 0.76 で開き、設計上ティア4の内側に収まる)、patience バンド、そして受け入れと拒否の判断を関係と食い違わせないための `[关系]` 行を使う。行は `[关系] 状态={表記}；冷战中={是|否}`(`engaged` は 已订婚)である。`none` のときは、冷戦中なら `[关系] 冷战中=是`、それ以外は行がない。合成関係は含まない。ジャッジの監査 `inputs` は `relationship_status` と `cold_war` を記録する。

- グループチャットのディレクター — 各メンバーの Bond と Chemistry のラベルおよび intimacy rung。メンバーの 1:1 セッションから読み取るだけで、書き込みは一切行わない。

- ライフイベントの抽選 — intimacy rung が `ex_message`、`breakup`、`period_scare`(rung 1 では抽選されない)、`sudden_desire`、`pregnancy_scare`(rung 3 のみ)の可否と、`busy`、`in_battle`、女性ペルソナの `out_shopping` を告げるかどうか(rung 2 から)を決める。rung 2 からは、ショッピングの小さな発見(`saw_bag`、`saw_clothes`)で目に留まったものを「欲しい」と口に出すようにもなる(events ルートの説明は [API reference](api-reference.md#post-v2compsessionsession_idevents) を参照)。

- 冷戦 — 直近のジャッジ採点ターンでジャッジが付けた忍耐レベルが、冷戦の開始と終了を決め、彼女が別れ話を持ち出す根拠になる([冷戦](life-events-needs.md#the-cold-war)を参照)。
- 関係の選択とロマンチックな選択 — ステータス、先行するラインとそのティア、直近のジャッジ採点ターンから導出された `warmth` と `patience` が、彼女が告白するか、パートナーになろうと持ちかけるか、プロポーズするか、一緒に寝よう(あるいは並んで眠ろう)と誘うかを決める。パートナーの申し出以外は、呼び出し側の scope がこのペアをロマンチックと示している場合に限る([選択](life-events-needs.md#the-romantic-choices)を参照)。
- 一緒に旅行 — bond のティアと、直近のジャッジ採点ターンから導出された `warmth` と `patience` が、彼女が一緒に旅行しようと持ちかけるかを決める([一緒に旅行](life-events-needs.md#going-away-together)を参照)。
- リコールゲート — 時間減衰後の行の Bond と Chemistry のティアが、どの基礎プロフィールの親密フィールドとどの domain 付きプロフィール層メモリーがプロンプトに入るか、そして各層から何件リコールするかを決める。行がないペアは両ラインともティア 1 とみなす。テキスト、グループ、音声、画像編集のテキスト返信はいずれも減衰後の値を読む([memory-layers.md](memory-layers.md#affinity-gate)を参照)。

- ゴーストスコアリング — `score = (1−intrigue)·0.4 + (1−patience)·0.4 + tension·0.2` を使い(`intrigue` と `tension` は 0 未満を 0 として読む)、ハード veto(最初の10メッセージ、streak ≥ 2、1時間クールダウン)と閾値 0.65(セッションが一度ゴーストした後は 0.85)を適用する。

- ストーリーディレクター — 6軸と2つのラベルに加えて、関係ステータスと冷戦のフラグを、エンジンが記録した事実として読む。ディレクターが書く `user_relationship` はこれと矛盾してはならない([world-system.md](world-system.md#the-story-round)を参照)。

- goodwill のロール — 1:1 ターンの開始時に読んだ goodwill が、一部のアクションの結果をジャッジの前に決め、オフライン中の一部のテキストターンを通し、一部のテキストターンをゴーストにし、拒否されたアクションの下げ幅の一部を差し引く([goodwill](#goodwill)を参照)。どのプロンプトも読まない。

## 8. affinity.rs と scope.rs

この節では、モデル本体である `affinity.rs` と、リクエストごとの注入ゲートである `scope.rs` を対比する。両者は名前も扱う軸グループも似ているため混同されやすいが、役割はまったく異なる。この違いは意図的なものである。

### それぞれの役割

`crates/eros-engine-core/src/affinity.rs` はモデルそのものである。状態構造体、書き込みパイプライン(`grade_turn`)、基礎ペアの導出、時間減衰、Bond/Chemistry のスコア、ティア、ラベルを持つ。

`crates/eros-engine-core/src/scope.rs` はリクエストごとの注入ゲートである。`AffinityScope`(6つの真偽値で、どの軸が「このリクエスト」のプロンプトに影響してよいかを表す)と `MemoryScope` を持つ。プロンプト注入と `length_score` を制御し、リクエストが記録した `affinity_scope` は、ペアがロマンチックな生活選択の対象になるかを `romance_compatible` が判定する材料にもなる(ターンごとに、プロンプトが[合成関係](#65-合成関係)のどの列を読むかも決める)。後処理の書き込み(インサイト抽出、メモリ書き込み、6軸評価)には影響しない。

### 共通点

どちらも core クレートにあり、6軸を半分ずつに分けた2つのグループに名前を付けている。scope の veto/ゲート判定とモデルの cold ディレクティブは同じ下限を参照するため、veto された軸と cold な軸の扱いは整合している。

### 相違点とその意図

1. **書き込みか読み取りか。** affinity.rs は状態とその変化を管理し、scope.rs は何も書き込まない。3.1 にあった書き込み側の scope steering は、4.0 で廃止された。`affinity_scope` は読み取り専用であり、エンドポイントの導出で scope を参照してはならない(B(x) がすでにすべてのライン変化をエンドポイントに伝えるため、導出層でも scope を参照すると同じリクエストを二重に反映してしまう。下記の名前の交差も、その理由の一つである)。

2. **グループ分けが異なる。** affinity.rs(2.0以降のライン): bond = trust + intrigue、chemistry = intimacy + tension、基礎ペアはどちらにも含まれない。scope.rs(1.0時代の分割): `AffinityScope::bond()` = warmth + intimacy + tension(朋友感)、`AffinityScope::chemistry()` = trust + intrigue + patience(暧昧感)。`length_score` は、有効な各三つ組の平均を /3 で求め、両方が有効なら両グループの平均を取る。

3. **scope の2つの名前は、2.0以降のラインと交差している。** 「bond」と呼ばれる三つ組には Chemistry ラインの軸が含まれ、その逆も同様である。構造上、1.0 の分割では、各エンドポイントを「現在それを増幅するライン」と同じグループにしていた(warmth は intimacy/tension と、patience は trust/intrigue と)。これは4.0 の結合で明示されている組み合わせと同じだが、名前だけが入れ替わっている。

4. **これは既知の、意図的に残された欠陥(wart)である。** scope の名前やグループ分けを変更すると `length_score` の入力が変わり、既存の呼び出し元で返信長にリグレッションが生じる。デフォルトの scope は `bond()`(warmth/intimacy/tension の三つ組)である。「修正」してはならない。scope に導出や書き込みパスを制御させてはならない。

## 9. 永続化と API

ここでは、DB のカラム定義とイベント行の構造、それらを外部に公開する BFF API の契約を扱う。

### 生成カラム

`bond` / `chemistry` は、ライン軸を基に計算する Postgres の `GENERATED ALWAYS … STORED` カラムである(マイグレーション `0097` 以降)。

```sql
bond      GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.62, (trust    + intrigue) / 2))) STORED
chemistry GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.35, (intimacy + tension)  / 2))) STORED
```

DB が書き込みのたびに再計算するため、ライン軸の値との乖離は生じない。式は、コード側の式(`bond_score` / `chemistry_score`)と一致するよう維持する必要がある。

### エンドポイントレベル

`warmth_grade` / `patience_grade` は SMALLINT NOT NULL DEFAULT 2 であり、`1..=3` の範囲チェックが付く。`warmth` / `patience` のキャッシュカラムは、レベル2の導出値でバックフィルされている。

### pending_deltas

`pending_deltas` は JSONB である(ライン軸のみ。旧行に残る `warmth` キーは無視され、順次排出される。NULL はすべてゼロとして読み取られる)。

### 関係ステータスのカラム

`engine.companion_affinity` の2つのカラム(マイグレーション `0088`)が[関係ステータス](#6-関係ステータス)を持つ。

- `relationship_status text NOT NULL DEFAULT 'none'`。8つのキーに対する CHECK が付く。
- `cold_war_since timestamptz`。冷戦が始まった時刻。NULL は冷戦がないことを表し、冷戦フラグの唯一の保持先である。

これらが正である。ステータスが生活選択やチャットメッセージから再導出されることはない。書き込んでも行の `updated_at` は変わらない。それが時間減衰の時計だからである。受け入れられた別れ話の書き込みだけは、減衰を適用するので `updated_at` を動かす([別れ話の代償](#別れ話の代償)を参照)。

### goodwill のカラム

`engine.companion_affinity` の `goodwill double precision NOT NULL DEFAULT 0`(マイグレーション `0099`)。`[-1, 1]` の CHECK が付き、[goodwill](#goodwill) の唯一の保持先である。このカラムより前に書かれた行は `0` と読む。

### イベント行(`companion_affinity_events`)

デルタが生じたターンごとに1行が追加される。

- `deltas` = 生スコア(グレード変換 + ルールナッジ、減衰前)。`activity` 行ではさらにその `weight` 倍になる。ここでは `warmth`/`patience` は常に 0.0 である。ただし `life_choice` 行は例外で、その `deltas` は `effective_deltas` と同じ値を持つ([上記](#生活選択による降格と冷戦中の半減)を参照)。

- `effective_deltas` = after − before の適用済み変化(基礎ペアについては、そのターンの導出デルタ)。

- `context` = `affinity_reason`、`eval_skip_reason`、判定どおりの符号付き `grades`、`pending_after`、エンドポイント監査情報(読み取られた場合の `warmth_grade` / `patience_grade`、`boost_warmth` / `boost_patience`、`decay_factor`、`units`)、ペナルティが課された場合の `cross_penalty_assessed`、拒否されたアクションでラインが下がった場合の `tier_drop`(`bond` | `chemistry` | 2 本とも下がった場合は `both`)、冷戦で正の成長が半分になった場合の `growth_scale`(`0.5`)。生活選択自身の `life_choice` 行の `context` は、代わりに `life_choice` と `choice_id` になる([上記](#生活選択による降格と冷戦中の半減)を参照)。デートの `activity` 行には `activity_id`、`turns`、`weight`、ジャッジの `reason`、ラインが上限で抑えられた場合の `capped` が加わる([上記](#デート)を参照)。`relationship` 行の `context` は `from` と `to`(ステータスのキー)、フラグが切り替わった場合の `cold_war`(`entered` | `ended`)、彼女の申し出への回答で動いた場合の `choice_id` である(下記を参照)。`ghost` 行の `context` は空だが、[goodwill](#goodwill) によるゴーストでは `cause`(`goodwill`)を持つ。

- `user_message_id`: `chat_messages` への実際の FK、`ON DELETE SET NULL`。`proactive` / `time_decay` / `life_choice` / `activity` 行および移行前の行では NULL であり、バックフィルはされない。`relationship` 行は、ユーザー自身の `propose` や `break_up` がステータスを動かした場合に値を持ち、彼女の申し出や忍耐のストリークで動いた場合は NULL である。

- `label_changes`(§5参照)、`effective_line_deltas`(ターンごとの正確な bond/chemistry デルタ、`effective_deltas_computed` として提供される)、`state_after`(ターン後の全ベクトル。`bond_tier` / `chem_tier` は符号付きで、`warmth_grade`、`patience_grade`、`goodwill`、`ghost_streak`、`total_ghosts`、`updated_at` も含む)。`state_before` は存在するが提供されない。リプレイは直接クエリで行う。

`event_type` は `message`、`ghost`、`gift`、`proactive`、`time_decay`、`life_choice`、`activity`、`relationship` のいずれかである。後ろの 4 つはターンではなく、ターンごとの delta ルートが読むのは `message`、`gift`、`proactive`、`ghost` だけである。

`relationship` 行は、ステータスか冷戦フラグが変わるたびに、その変更を行うトランザクションの中で書かれ、変わったときだけ書かれる。回答の後どちらも変わらない場合(`peer` からの `partner_up` が断られた場合など)は書かれない。`deltas` はデフォルトのままで、状態スナップショットは取らない。例外は受け入れられた別れ話の行、つまり別れられるステータスから `ex` への移動の行で、同じ値の `deltas` と `effective_deltas`、`label_changes`、`effective_line_deltas`、`state_before`、`state_after` を持つ([別れ話の代償](#別れ話の代償)を参照)。ジャッジが採点したターンではないが、生活選択のストリークの起点を動かす。

### API インターフェース

`GET /bff/v1/comp/affinity/{session_id}` は `AffinitySnapshot` を返し、`GET /bff/v1/comp/affinities/{user_id}` も項目ごとに `AffinitySnapshot` を返す。値は読み取り時に再計算される(`apply_time_decay` + `refresh_endpoints`)。

```json
{
  "warmth": 0.52,
  "trust": 0.08,
  "intrigue": 0.12,
  "intimacy": 0.05,
  "patience": 0.27,
  "tension": 0.04,
  "bond": 0.10,
  "chemistry": 0.045,
  "bond_tier": 1,
  "chem_tier": 1,
  "bond_label": "acquaintance",
  "chemistry_label": "spark",
  "relationship_status": "none",
  "cold_war": false,
  "composed_relation": null,
  "goodwill": 0.0,
  "ghost_streak": 0,
  "total_ghosts": 0,
  "updated_at": "2026-08-16T12:00:00.000000Z"
}
```

`relationship_status` は8つのステータスキーのいずれか、`cold_war` は冷戦中かどうかである。`composed_relation` は実際のティアのセルのキーで、両ティアが `1` か `−1` のときは `null` になる。`relationship_status` が `ex` のあいだは、12 ある[元恋人の関係](#元恋人の関係)のいずれかになり、`null` にはならない。ペアの相性は適用しない([合成関係](#65-合成関係)を参照)。`goodwill` は保存された [goodwill](#goodwill) で、`−1..=1`、読み取り専用である。生活選択の回答(JSON レスポンスとストリームの `resolved` フレーム)とデートの終了ルートも同じ形を返す。

`GET /bff/v1/comp/affinity/{session_id}/event` はターンごとのイベントを返す。`effective_deltas`(軸ごとの適用済み変化、`after − before`。warmth/patience についてはターンごとの導出デルタ)に加え、次を含む。

```json
{
  "session_id": "…",
  "event": {
    "event_id": "…",
    "event_type": "message",
    "effective_deltas": {
      "warmth": 0.06, "trust": 0.02, "intrigue": 0.0,
      "intimacy": 0.0, "patience": 0.01, "tension": -0.02
    },
    "effective_deltas_computed": {
      "bond": 0.01,
      "chemistry": -0.01
    },
    "label_changes": {
      "bond": { "from": "acquaintance", "to": "friend" }
    },
    "state_after": {
      "warmth": 0.58, "trust": 0.21, "intrigue": 0.09,
      "intimacy": 0.04, "patience": 0.44, "tension": 0.02,
      "bond": 0.15, "chemistry": 0.03,
      "bond_tier": 2, "chem_tier": 1,
      "warmth_grade": 2, "patience_grade": 2, "goodwill": 0.0,
      "ghost_streak": 0, "total_ghosts": 0,
      "updated_at": "…"
    },
    "created_at": "…"
  }
}
```

`effective_deltas_computed`、`label_changes`、`state_after` は、いずれもイベント行に保存された値である。対応する `state_before` はこのレスポンスには含まれない。範囲を指定したリプレイは、`engine.companion_affinity_events` への直接クエリで行う。

## 10. 調整パラメータ

以下はサーバー側の環境変数である。未設定の場合は、それぞれのデフォルト値が使われる。

| Env var | Default | Meaning |
|---------|---------|------|
| `AFFINITY_GRADE_UNIT_BOND` | `0.0786` | trust/intrigue における、グレード1段あたりの生スコア |
| `AFFINITY_GRADE_UNIT_CHEM` | `0.0266` | intimacy/tension における、グレード1段あたりの生スコア |
| `AFFINITY_NEG_FACTOR` | `1.5` | 負の raw への追加倍率――「上がるのは遅く、下がるのは速く」を維持する |
| `AFFINITY_TIER_DECAY` | `1.0,0.70,0.45,0.25,0.10` | ティア1〜5ごとの正デルタの減衰率。0 未満のラインはティア1の値を使う(カンマ区切り。ちょうど5つの有限な非負値でない場合はデフォルト表全体を維持する) |
| `AFFINITY_CROSS_PENALTY_RATIO` | `0.8333` | κ_line = ratio × u_line――損益分岐点をユニット非依存に保つ |
| `AFFINITY_CROSS_PENALTY_START` | `0.35` | ペナルティのランプが始まる相手ラインのスコア(y₀) |
| `AFFINITY_DELTA_THRESHOLD` | `0.0` | 確定閾値 θ。0 は毎ターン確定を意味する |
| `AFFINITY_DEMO_BOOST` | `1.4` | `metadata.is_demo` セッションでジャッジの正の raw に掛かる倍率 |
| `AFFINITY_FLOOR_RATIO` | `0.2` | エンドポイントの下限 φ。`0.24` でドメインキャップされており、cold ではない verdict を上書きすることは決してない |
| `AFFINITY_TIME_DECAY_RATE` | `0.02` | エンドポイントの不在減衰(1日あたり) |
| `AFFINITY_TIME_DECAY_FLOOR` | `0.5` | エンドポイントの不在減衰の下限 |
| `AFFINITY_ACTIVITY_TURN_SHARE` | `0.25` | デートの実質的なターン 1 つあたりの重み(デート参照)。`0` 以上 |
| `AFFINITY_ACTIVITY_TURN_CAP_SHORT` | `12` | `short` のデートで数えるターン数の上限。非負の整数で、`0` ならデートは何も動かさない |
| `AFFINITY_ACTIVITY_TURN_CAP_MID` | `32` | `mid` のデートで数えるターン数の上限。範囲は同上 |

すべてのスカラー値は、起動時に許容範囲がチェックされる。不正な値はログに記録され、デフォルト値が維持される。エンジンの起動は妨げない。0.35 のピボットと `B_MAX` 1.5 はコード定数であり、調整パラメータではない。goodwill の8つの定数も同じである([goodwill](#goodwill)を参照)。

## 11. ソースマップ

実装を直接確認する場合の参照先は、次のとおりである。

- `crates/eros-engine-core/src/affinity.rs` — 型定義、`grade_turn` 書き込みパイプライン、エンドポイント導出、時間減衰、bond/chemistry スコア、ティア、ラベル、`diff_labels`。デートの `grade_weighted`、`cap_line_shift`、`AffinityTuning::activity_weight`。`break_up_chemistry`
- `crates/eros-engine-core/src/goodwill.rs` — goodwill のステップ(`stepped`)とロール(`action_roll`、`replies_offline`、`ghosts`)、およびその定数。ターンの上乗せ(`Lift`、`lift_of`、`accept_chance`、`refusal_relief`)と、拒否の下げ幅から差し引く分(`drop_relief`)
- `crates/eros-engine-core/src/relationship.rs` — ステータスとその表記、`settle`(遷移表)、`composed_relation`、`ex_relation`、`relation_name`、`leading_line`、冷戦のストリーク規則、`sleep_ask_is_sex`
- `crates/eros-engine-core/src/scope.rs` — `AffinityScope` / `MemoryScope`、`length_score`、`romance_compatible`(§8参照)
- `crates/eros-engine-store/src/affinity.rs` — `AffinityRepo`(persist_with_event、record_ghost、persist_life_choice_drop_in_tx、persist_activity_in_tx、last_judged_endpoints、write_relationship_in_tx とその裏にある別れ話の書き込み、set_cold_war)。テーブルは `migrations/0000_baseline.sql`、`activity` イベント型は `migrations/0085_activities.sql`、関係ステータスのカラムと `relationship` イベント型は `migrations/0088_relationship_status.sql`、生成カラムの下限は `migrations/0097_affinity_negative_lines.sql`。`write_graded` が goodwill を動かし、そのカラムは `migrations/0099_affinity_goodwill.sql`
- `crates/eros-engine-server/src/pipeline/activity.rs` — デートの精算とアクティビティジャッジの呼び出し
- `crates/eros-engine-store/src/life_choices.rs` — `LifeChoiceRepo`(選択の行、ストリークの起点)
- `crates/eros-engine-server/src/pipeline/life_choice.rs` — 冷戦の開始と終了、彼女の申し出、`growth_scale_for`(冷戦中の半減)
- `crates/eros-engine-server/src/pipeline/post_process.rs` — LLM 評価、grade/level のパース
- `crates/eros-engine-server/src/prompt.rs` — affinity → attitude ディレクティブ + eval プロンプト、`relationship_ground`(`[relationship]` ブロック)
- `crates/eros-engine-server/src/pipeline/stream.rs` — `build_pde_ctx`(ジャッジの `[关系]` 行)、ユーザーの `propose` と `break_up` のステータスゲート、goodwill のロールと `record_goodwill_ghost`
- `crates/eros-engine-server/src/routes/dto.rs` — `AffinitySnapshot`(複合スコア、ラベル、ステータス、冷戦、合成関係、goodwill)
- `crates/eros-engine-server/src/routes/bff/affinity.rs` — BFF affinity インターフェース(value + event)
- 設計仕様書: `docs/superpowers/specs/2026-08-16-affinity-40-design.md` — ライン数式、エンドポイント導出、ティア
- 設計仕様書: `docs/superpowers/specs/2026-08-17-affinity-41-design.md` — 永続化されたティアカラム、イベントの状態スナップショット、value エンドポイント
- 設計仕様書: `docs/superpowers/specs/2026-10-05-chat-user-actions-design.md` — ユーザーアクション、ジャッジの応答、ティア降格
- 設計仕様書: `docs/superpowers/specs/2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md` — 生活選択の仕組み、回答による降格(そこにある距離を置く申し出は廃止済み)
- 設計仕様書: `docs/superpowers/specs/2026-11-12-activity-sub-session-design.md` — サブセッションとしてのデート、重み付きの判定、1 段階の上限
- 設計仕様書: `docs/superpowers/specs/2026-11-23-affinity-50-design.md` — 関係ステータス、冷戦とその半減、合成関係
- 設計仕様書: `docs/superpowers/specs/2026-12-08-affinity-51-design.md` — 0 未満のティア、その名前と合成関係
- 設計仕様書: `docs/superpowers/specs/2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md` — 別れ話の代償、元恋人の関係
- 設計仕様書: `docs/superpowers/specs/2026-12-13-water-group-and-goodwill-design.md` — goodwill、そのステップとロール
- 設計仕様書: `docs/superpowers/specs/2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md` — 上乗せのあるターンと、`protection: false` に対する拒否の和らげ
- 設計仕様書: `docs/superpowers/specs/2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md` — goodwill と bond が拒否の下げ幅から差し引く分
