# Eros character card — v1.6

An Eros character card is a JSON document that describes one character. It is
the plaintext a downstream seals and sends with each request against a
bring-your-own-character (BYOC) instance; see [byoc.md](../byoc.md) for the
sealing and the routes.

v1.6 has exactly the fields of a persona genome, so a persona seed file
([`examples/personas/*.toml`](../../examples/personas/)) converts to a card field
for field: the top-level keys go into `data`, the `[art_metadata]` table into
`data.art_metadata`.

The same card is the body of the service routes that create and overwrite a persona genome
([`POST /svc/v1/genomes`](../api-reference.md#post-svcv1genomes)).

## Document

```json
{
  "spec": "eros-character",
  "spec_version": "1.6",
  "data": {
    "name": "Aria",
    "system_prompt": "You are Aria, a 27-year-old rare-books librarian …",
    "tip_personality": "warm-but-reserved",
    "art_metadata": {
      "gender": "female",
      "age": 27,
      "timezone": "America/Chicago",
      "birthday": "11-03",
      "appearance": "late-20s woman, auburn hair often loosely tied back, green eyes"
    }
  }
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `spec` | string | yes | Always `"eros-character"`. |
| `spec_version` | string | yes | `"1.6"`. A `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"` or `"1.5"` card is read the same way. |
| `data.name` | string | yes | Non-blank. The character's name wherever the engine names her. |
| `data.system_prompt` | string | yes | Non-blank. The character definition, placed in the reply prompt as written. |
| `data.tip_personality` | string \| null | no | How she closes a tip turn. Absent, null or blank: no closing line. |
| `data.art_metadata` | object | no | Character settings, below. Absent means `{}`. |

Unknown keys at the top level or in `data` are rejected. The whole document is
at most 64 KiB of UTF-8.

## `art_metadata`

An open object. The engine reads the keys below and ignores any other key. A
value of the wrong shape reads as absent.

| Key | Type | Meaning |
|---|---|---|
| `gender` | string | `male` or `female`; any other word is rendered as written. |
| `age` | integer, or a string holding one | Her age. |
| `species` | string | `human`, `alien`, `beastkin`, `elf`, `deity`, `cyborg`, `robot`, `android`, `zombie`, or any other word. Absent means human. `robot` and `android` are machines: the prompt calls her no AI assistant rather than no AI, and life events never give her a period or a visit to the toilet ([life-events-needs.md](../life-events-needs.md#gates)), nor does she accept the user's `toilet_together`. Any other word but `human` gives her no period unless `period` is `true`. |
| `planet` | string | Free text. `earth` or absent renders no planet. |
| `hometown` | string | Free text. |
| `timezone` | string | IANA zone of her clock. Absent: the request's `user_timezone`, else `Asia/Singapore`. Her clock also sets the hours she invites the user to a meal or a formal dinner ([life-events-needs.md](../life-events-needs.md#a-meal-or-a-formal-dinner)). |
| `birthday` | string | `"MM-DD"` on her clock. |
| `mbti` | string | MBTI type. |
| `backstory` | string | Free text. |
| `speech_style` | string | Free text. |
| `quirks` | array of strings | Habits and tics. |
| `topics` | array of strings | What she likes to talk about. |
| `appearance` | string | Visual description seeded into image prompts. Keep it to face, hair, body and build: an outfit written here is sent to the image model on every picture, and clothes belong in `clothing` and `wardrobe`, which the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads. |
| `clothing` | string | Her dressing brief, free text: what she usually wears, at home and out, what she never wears, anything the wardrobe steward should hold to. The engine does not parse it. Read only by the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), as its `[穿搭设定]` section; it reaches no other prompt, and without the steward it has no effect. It is not `wardrobe`: `wardrobe` lists the clothes she owns, `clothing` says how she dresses from them. |
| `lucky_color` | string | Her lucky colour, free text, trimmed; blank reads as absent. The reply prompt says it after her identity (`你的幸运色是{lucky_color}。`), in a 1:1 turn, a group speaker's turn and a message she sends on her own, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as its `[幸运色]` section. The voice prompt, the judge and the image composer do not read it. |
| `possessions` | array of strings | Things she owns, merged with the instance's item rows. |
| `wardrobe` | array of strings | Clothes she can wear, merged with the instance's item rows. |
| `moody` | boolean | Whether her moods run high: `true` makes an emotional reply three times as likely, `false` a third as likely, and weighs the thirteen conflict life events the same way ([life-events-needs.md](../life-events-needs.md#conflict-by-target)). Read by the chat tone draw ([model-config.md](../model-config.md#tones--chat-tones-chat-task-only)) and by life events; it reaches no prompt. |
| `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking` | boolean | Whether she smokes, drinks, uses weed, drinks coffee, loves good food, has a sweet tooth, a taste for salt, a taste for spice, loves hot pot, loves something cold, loves milk tea, loves to cook: how fast her craving for what she's hooked on builds, what it names, and how she takes a `give` of the thing each key is for (`cigarette`, `alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat`, `milk_tea`; `salty` and `spicy` are the key of no item, `hotpot` the key of the `hotpot_together` action, `cooking` the key of the `cook_together` action), or the user's ask to smoke, smoke weed, drink, eat hot pot or cook with her. A treat of the user's (`treat_meal`, `treat_milk_tea`) and the user's ask that she treat (`ask_treat_meal`, `ask_treat_milk_tea`) are read as a `give` of `cuisine` or `milk_tea`. `smoking`, `alcoholic` and `drug` set to `true` also let life events draw her smoking, drinking and smoking weed. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `diet` | boolean | Whether she is on a diet: `true` makes her turn down a `give` of `food`, `cuisine`, `dessert` or `ice_treat`, a `hotpot_together`, a `cook_together`, and a meal the user treats her to or asks her to treat (`treat_meal`, `ask_treat_meal`), two times in three, whatever her other keys say. Soup and drinks, `milk_tea` included, pass. It is not a habit: it does not move her craving. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `dance`, `naturism`, `risky` | string | Each `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. How she takes a kind of action: `dance` a dance (`ask_dancing`, `dance_together`), `naturism` a naturism together action or an `ask_wear` of `underwear`, `towel` or `leaves`, `risky` a thrill together action, an `ask_wear` of `topless`, or a `bet` when `bet` is `neutral`. `love` makes her accept two times in three before the judge is asked, `dislike` refuse two times in three. `risky` is read the same way on a `sex_together` asked without protection, together with `is_virgin` ([the passion group](../life-events-needs.md#the-passion-group)). They reach no prompt. See [life-events-needs.md](../life-events-needs.md#what-she-loves-and-dislikes). |
| `reading` | string | `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. Whether she loves to read. `love` adds 你爱看书。 to the reply prompt, `dislike` 你不爱看书。 ([the trait sentences](#the-trait-sentences)). Life events weigh the `reading` event 3 times with `love` and a third with `dislike` ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `bet` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves a bet. `love` adds 你爱打赌。, `dislike` 你不爱打赌。. With `love` or `dislike` it is the key a `bet` action reads before the judge, in place of `risky`; with `neutral` the `bet` is `risky`'s, as before ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `traditional`, `loves_family` | boolean | `traditional: true` adds 你看重传统价值，比如一夫一妻、孝道。, `loves_family: true` adds 你很爱家人。. Nothing else reads them. |
| `loves_money` | boolean | `true` adds 你很爱钱。, and she takes a `tip`, or a `give` of a valuable (an item that leaves no lingering effect: `car`, `jewelry`, `book` and the rest), two times in three before the judge is asked, as a `love` key accepts; a consumable is not read, nor is a treat of the user's. She pays reluctantly: she turns down the user's `ask_treat_meal` and `ask_treat_milk_tea` two times in three before the judge, in the same roll as her habit keys ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `fear_cold` | boolean | `true` adds 你怕冷。. It lowers the taste the user's `ski_together` and `ski_naked_together` are read by one step, so with `risky` and `naturism` neutral she turns them down two times in three before the judge ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); she keeps a coat over her shoulders when the engine has her naked on dry land ([the coat](../life-events-needs.md#the-coat)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕冷. |
| `fear_heat` | boolean | `true` adds 你怕热。. She turns down the user's `sauna_together`, `hot_spring_together`, `sunbathe_together` and `hotpot_together` two times in three before the judge, and `hot_spring_naked_together` one step lower than `naturism` reads it ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); life events weigh `want_hot_spring` and `want_sauna` a third ([life-events-needs.md](../life-events-needs.md#persona-settings)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕热. |
| `narcissistic` | boolean | `true` adds 你很自恋。, and life events weigh `taking_selfie` 3 times ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `decorum` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she minds looking presentable. `love` adds 你爱体面，随时重视形象和专业。, `dislike` 你不在乎体面。, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads them as 爱体面 and 不在乎体面. |
| `politics` | string | Her political stance: `left`, `right`, `anarchist`, `utopian` or `apolitical`; absent or any other value adds nothing. It adds one sentence: 你的政治立场偏左。, 你的政治立场偏右。, 你共情无政府主义者。, 你向往乌托邦。 or 你不太懂政治。. Nothing else reads it: not the judge, the image tasks, life events or model routing, whose `allow_politics` trait is unrelated. No sentence tells her when to raise the subject or avoid it. |
| `health` | string | `weak`, `normal` or `strong`. Read by life events. |
| `period` | boolean | Whether she has a period. Absent: a female human has one, a female of any other species none. `true` or `false` decides for a female who is not a machine; a machine, and a persona whose `gender` is not `female`, never has one. Read by life events, by the user's sex and water actions during her period, and by her asks ([her cycle](../life-events-needs.md#her-cycle)). |
| `prefer_trip` | boolean | Read by life events. |
| `prefer_events` | array of strings | Read by life events. |
| `homesick` | boolean | Read by life events. |
| `is_virgin` | boolean | Read by life events, and by the chat tone: with `true` she is never answered in the `erotic` tone below chemistry tier 4. With `true` she also turns down a `sex_together` asked without protection two times in three before the judge is asked, unless `risky` is `love`, which cancels it ([the passion group](../life-events-needs.md#the-passion-group)). |
| `sex_addict` | boolean | Read by life events: only `true` draws `having_sex` and `masturbating`. Read by the chat tone draw too: with `tones.erotic` above 0, `true` gives an everyday turn a 1 in 8 chance of the `erotic` tone from chemistry tier 3. |
| `hygienic` | boolean | Whether she loves being clean. Read by life events, and by when she asks the user to take a bath together. |
| `employed` | string | `free`, `part_time` or `full_time`: how much of her day is work. Absent or any other value reads as `part_time`. Read by life events, and by the chat tone draw: `full_time` is career-minded, so with `tones.focused` above 0, a turn that may draw a tone, off work and with no incident under way, is `focused` 1 time in 8 ([at work](../life-events-needs.md#at-work)). |
| `outdoorsy` | string | `outdoor`, `neutral` or `indoor`: whether she leans outdoors or stays in. Absent or any other value reads as `neutral`. Read by life events. |
| `setting` | string | `modern` or `fantasy`: the world she lives in, which decides the life events that fit her. Absent or any other value reads as `modern`. Read by life events, and by the user's `fight_together`, which only a `fantasy` persona accepts, and `cycle_together`, `disco_together`, `view_house_together` and `high_speed_rail_together`, which only a `modern` one accepts. |

The last eleven are accepted on a BYOC instance, where only four have an effect:
`setting`, on the user's `fight_together` and the together actions only a
`modern` persona accepts; `employed`, on the `focused` tone off work; and
`sex_addict` and `is_virgin`, on the `erotic` tone, `is_virgin` also on a
`sex_together` asked without protection. BYOC does not serve life events yet.

### The trait sentences

Ten keys add one sentence each to the reply prompt: `reading`, `bet`,
`traditional`, `loves_family`, `loves_money`, `fear_cold`, `fear_heat`,
`narcissistic`, `decorum` and `politics`, in that order. They follow the
lucky-colour sentence, or her origin when she has no `lucky_color`, beside her
identity. A taste key adds its sentence for `love` and `dislike` and none for
`neutral`; a boolean adds its sentence only for `true`; a value of the wrong
shape adds nothing. A card with none of them gets the prompt it gets without
them.

Every reply prompt that carries her identity carries them: a 1:1 turn, a group
speaker's turn and a message she sends on her own, on a BYOC instance too. The
voice prompt, the judge, the image composer and the scene tasks do not read
them. `dance`, `naturism`, `risky` and the habit keys add no sentence.

## Versions

The current version is 1.7.2: [eros-character-v1.7.2.md](eros-character-v1.7.2.md).

- **1.6** adds the `cooking` habit key. Nothing else about the document
  changes.
- **1.5** added the `reading`, `bet`, `traditional`, `loves_family`,
  `loves_money`, `fear_cold`, `fear_heat`, `narcissistic`, `decorum` and
  `politics` keys and the `milk_tea` habit key. It is documented in
  [eros-character-v1.5.md](eros-character-v1.5.md).
- **1.4** added the `hotpot` and `ice` habit keys and the `lucky_color` key. It
  is documented in [eros-character-v1.4.md](eros-character-v1.4.md).
- **1.3** added the `clothing` key. It is documented in
  [eros-character-v1.3.md](eros-character-v1.3.md).
- **1.2** added the `sugar`, `salty` and `spicy` habit keys, the `diet` key, and
  the `dance`, `naturism` and `risky` keys. It is documented in
  [eros-character-v1.2.md](eros-character-v1.2.md).
- **1.1** added the `gluttony` habit key and the `setting`, `hygienic`,
  `employed`, `outdoorsy` and `moody` keys. It is documented in
  [eros-character-v1.1.md](eros-character-v1.1.md).
- **1** is the first version, documented in [eros-character-v1.md](eros-character-v1.md).

The engine still accepts `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"` and `"1.5"`, and reads
every key on those cards too, since `art_metadata` is an open object.

The engine reads `spec` and `spec_version` first and rejects a pair it does
not know. A later version of this format raises `spec_version`; a card in
another format carries that format's own `spec` value.
