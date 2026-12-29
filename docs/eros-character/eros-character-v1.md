# Eros character card — v1

An Eros character card is a JSON document that describes one character. It is
the plaintext a downstream seals and sends with each request against a
bring-your-own-character (BYOC) instance; see [byoc.md](../byoc.md) for the
sealing and the routes.

v1 has exactly the fields of a persona genome, so a persona seed file
([`examples/personas/*.toml`](../../examples/personas/)) converts to a card field
for field: the top-level keys go into `data`, the `[art_metadata]` table into
`data.art_metadata`.

The same card is the body of the service routes that create and overwrite a persona genome
([`POST /svc/v1/genomes`](../api-reference.md#post-svcv1genomes)).

## Document

```json
{
  "spec": "eros-character",
  "spec_version": "1",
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
| `spec_version` | string | yes | `"1"`. |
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
| `species` | string | `human`, `alien`, `beastkin`, `elf`, `deity`, `cyborg`, `robot`, `android`, `zombie`, or any other word. Absent means human. `robot` and `android` are machines: the prompt calls her no AI assistant rather than no AI, and life events never give her a period or a visit to the toilet ([life-events-needs.md](../life-events-needs.md#gates)), nor does she accept the user's `toilet_together`. Any other word but `human` gives her no period unless the 1.1 key `period` is `true` ([eros-character-v1.1.md](eros-character-v1.1.md#art_metadata)). |
| `planet` | string | Free text. `earth` or absent renders no planet. |
| `hometown` | string | Free text. |
| `timezone` | string | IANA zone of her clock. Absent: the request's `user_timezone`, else `Asia/Singapore`. |
| `birthday` | string | `"MM-DD"` on her clock. |
| `mbti` | string | MBTI type. |
| `backstory` | string | Free text. |
| `speech_style` | string | Free text. |
| `quirks` | array of strings | Habits and tics. |
| `topics` | array of strings | What she likes to talk about. |
| `appearance` | string | Visual description seeded into image prompts. |
| `possessions` | array of strings | Things she owns, merged with the instance's item rows. |
| `wardrobe` | array of strings | Clothes she can wear, merged with the instance's item rows. |
| `smoking`, `alcoholic`, `drug`, `coffee` | boolean | Whether she smokes, drinks, uses weed, drinks coffee: how she takes a `give` of each (and the user's ask to smoke, smoke weed or drink with her), how fast her craving for what she's hooked on builds, and what it names. `smoking`, `alcoholic` and `drug` set to `true` also let life events draw her smoking, drinking and smoking weed. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `health` | string | `weak`, `normal` or `strong`. Read by life events. |
| `prefer_trip` | boolean | Read by life events. |
| `prefer_events` | array of strings | Read by life events. |
| `homesick` | boolean | Read by life events. |
| `is_virgin` | boolean | Read by life events. |
| `sex_addict` | boolean | Read by life events: only `true` draws `having_sex` and `masturbating`. |

The last six are accepted in v1 and have no effect on a BYOC instance, since
BYOC does not serve life events yet.

## Versions

The current version is [2.0](eros-character-v2.0.md). [1.1](eros-character-v1.1.md)
added the `gluttony` habit key and the `setting`, `hygienic`, `employed`,
`outdoorsy` and `moody` keys; [1.2](eros-character-v1.2.md) added the `sugar`,
`salty` and `spicy` habit keys, the `diet` key, and the `dance`, `naturism` and
`risky` keys; [1.3](eros-character-v1.3.md) added the `clothing` key;
[1.4](eros-character-v1.4.md) added the `hotpot` and `ice` habit keys and the
`lucky_color` key; [1.5](eros-character-v1.5.md) added the `milk_tea` habit
key and the `reading`, `bet`, `traditional`, `loves_family`, `loves_money`,
`fear_cold`, `fear_heat`, `narcissistic`, `decorum` and `politics` keys;
[1.6](eros-character-v1.6.md) added the `cooking` habit key;
[1.6.1](eros-character-v1.6.1.md) added the
`empathy`, `carsick`, `avoidant`, `likes_butt`, `likes_chest`, `likes_legs`,
`music_taste`, `gaming`, `love_animal` and `underwear` keys, three `species`
words and twenty-four values of `setting`;
[1.6.2](eros-character-v1.6.2.md) added thirty-seven values of `setting`;
[1.7](eros-character-v1.7.md) let `setting` be an array of two to five worlds
and added the `lucky`, `cute`, `loves_stealing` and `funny` keys;
[1.7.1](eros-character-v1.7.1.md) removed four values of `setting`;
[1.7.2](eros-character-v1.7.2.md) removed six more, added `no_toilets`, made
four values premises and lets an array hold up to five places and eight
premises; [1.7.3](eros-character-v1.7.3.md) added the `sea_activities`,
`water`, `charity`, `tv`, `radio` and `jewelry` keys and two values of
`setting`; [1.7.4](eros-character-v1.7.4.md) added the `chronotype` key;
[1.7.5](eros-character-v1.7.5.md) added the premise `no_contraception`;
[1.7.6](eros-character-v1.7.6.md) added the `children` and `sentimental` keys;
2.0 added `data.phases`.

The engine reads `spec` and `spec_version` first and rejects a pair it does
not know. A later version of this format raises `spec_version`; a card in
another format carries that format's own `spec` value.
