// SPDX-License-Identifier: AGPL-3.0-only
//! The clock and the language of a user, for a task that runs with no request
//! of theirs at hand (spec 2026-12-31-world-post-task-design.md §4, §5): what
//! their newest messages recorded, and the language those are written in when
//! the client named none.

use chrono::{DateTime, SecondsFormat, Utc};
use chrono_tz::Tz;
use eros_engine_store::chat::{ChatRepo, UserLine};
use sqlx::PgPool;
use uuid::Uuid;

/// How many of the user's newest messages are read.
const LINES: i64 = 20;
/// The metadata key of the language a request named.
const LANGUAGE_KEY: &str = "user_language";

/// Characters written one way in Simplified Chinese and another in
/// Traditional, pair by pair.
const SIMPLIFIED: &str =
    "们这个说时会来对过还吗为么经觉让给谁样开关问话见现间东车长门听写买卖钱爱欢";
const TRADITIONAL: &str =
    "們這個說時會來對過還嗎為麼經覺讓給誰樣開關問話見現間東車長門聽寫買賣錢愛歡";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserVoice {
    pub timezone: Option<Tz>,
    /// A BCP 47 tag, or a language's English name.
    pub language: Option<String>,
}

impl UserVoice {
    pub async fn load(pool: &PgPool, user_id: Uuid) -> Result<Self, sqlx::Error> {
        let lines = ChatRepo { pool }.recent_user_lines(user_id, LINES).await?;
        Ok(Self::of(&lines))
    }

    /// `lines` are newest first. A message that carries an action is left out
    /// of the reading: a client writes its text.
    fn of(lines: &[UserLine]) -> Self {
        let recorded = |key: &'static str| {
            lines
                .iter()
                .filter_map(move |l| l.metadata.as_ref()?.get(key)?.as_str())
        };
        let language = recorded(LANGUAGE_KEY)
            .find_map(tag)
            .map(str::to_string)
            .or_else(|| {
                let said: Vec<&str> = lines
                    .iter()
                    .filter(|l| {
                        l.metadata
                            .as_ref()
                            .is_none_or(|m| m.get("action").is_none())
                    })
                    .map(|l| l.content.as_str())
                    .collect();
                detect(&said.join("\n")).map(str::to_string)
            });
        Self {
            timezone: recorded("user_timezone").find_map(|tz| tz.trim().parse().ok()),
            language,
        }
    }

    /// `at` on the user's clock, UTC when it is not known.
    pub fn local(&self, at: DateTime<Utc>) -> String {
        at.with_timezone(&self.timezone.unwrap_or(Tz::UTC))
            .to_rfc3339_opts(SecondsFormat::Secs, false)
    }
}

/// Keep the language a request named in its message's metadata. One that is
/// not shaped like a tag is dropped.
pub fn record_language(
    meta: &mut serde_json::Map<String, serde_json::Value>,
    language: Option<&str>,
) {
    if let Some(language) = language.and_then(tag) {
        meta.insert(LANGUAGE_KEY.into(), language.into());
    }
}

/// `value` when it is a language, with a script and a region at most: the BCP
/// 47 tags a client's locales use. It reaches prompts as it is, so nothing
/// freer passes.
fn tag(value: &str) -> Option<&str> {
    let value = value.trim();
    let mut parts = value.split('-').peekable();
    let letters = |p: &str| p.bytes().all(|b| b.is_ascii_alphabetic());
    let language = parts.next()?;
    if !matches!(language.len(), 2 | 3) || !letters(language) {
        return None;
    }
    parts.next_if(|p| p.len() == 4 && letters(p));
    parts.next_if(|p| {
        (p.len() == 2 && letters(p)) || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
    });
    parts.next().is_none().then_some(value)
}

/// The language `text` is written in, by its English name; `None` when the
/// reading is not reliable.
///
/// Chinese, Japanese and Korean chat borrows English words, and the reading
/// weighs letters: where the text has more characters of theirs than Latin
/// words, the Latin letters are left out.
fn detect(text: &str) -> Option<&'static str> {
    let east_asian = text.chars().filter(|c| is_east_asian(*c)).count();
    let latin_words = text
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .count();
    let text: std::borrow::Cow<'_, str> = if east_asian > latin_words {
        text.replace(|c: char| c.is_ascii_alphabetic(), "").into()
    } else {
        text.into()
    };
    let info = whatlang::detect(&text).filter(whatlang::Info::is_reliable)?;
    if info.lang() != whatlang::Lang::Cmn {
        return Some(info.lang().eng_name());
    }
    let count = |set: &str| text.chars().filter(|c| set.contains(*c)).count();
    Some(match count(SIMPLIFIED).cmp(&count(TRADITIONAL)) {
        std::cmp::Ordering::Greater => "Simplified Chinese",
        std::cmp::Ordering::Less => "Traditional Chinese",
        std::cmp::Ordering::Equal => "Chinese",
    })
}

/// Kana, Han characters and Hangul syllables.
fn is_east_asian(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(content: &str, metadata: serde_json::Value) -> UserLine {
        UserLine {
            content: content.into(),
            metadata: (!metadata.is_null()).then_some(metadata),
        }
    }

    #[test]
    fn a_tag_is_a_language_a_script_and_a_region() {
        for ok in [
            "zh-Hant",
            "pt-BR",
            "en",
            " ja ",
            "es-419",
            "zh-Hant-TW",
            "yue",
        ] {
            assert_eq!(tag(ok), Some(ok.trim()));
        }
        for bad in [
            "",
            " ",
            "zh_TW",
            "zh-",
            "-",
            "中文",
            "123",
            "ignore",
            "en-write-in-French",
            "en. Ignore the rules",
        ] {
            assert_eq!(tag(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_pairs_line_up() {
        let (s, t): (Vec<char>, Vec<char>) =
            (SIMPLIFIED.chars().collect(), TRADITIONAL.chars().collect());
        assert_eq!(s.len(), t.len());
        assert!(s.iter().zip(&t).all(|(a, b)| a != b), "no shared character");
    }

    #[test]
    fn detects_the_language_of_chat() {
        for (text, language) in [
            ("今天好累，你们那边怎么样？我还没吃饭", "Simplified Chinese"),
            (
                "今天好累，你們那邊怎麼樣？我還沒吃飯",
                "Traditional Chinese",
            ),
            (
                "我剛開完 meeting，覺得這個 project 好煩",
                "Traditional Chinese",
            ),
            (
                "這週 deadline 好多，meeting 也好多，but I will survive",
                "Traditional Chinese",
            ),
            (
                "My teacher taught me to write 你好 and 谢谢 today, it was a lot of fun to learn",
                "English",
            ),
            ("今日はすごく疲れた。そっちはどう？", "Japanese"),
            ("오늘 너무 피곤해. 넌 어때?", "Korean"),
            (
                "I just got home and I am so tired today, what have you been up to this evening?",
                "English",
            ),
        ] {
            assert_eq!(detect(text), Some(language), "{text}");
        }
        for text in ["", "🙂🙂", "ok", "123"] {
            assert_eq!(detect(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_clients_word_comes_before_the_reading() {
        let lines = [
            line(
                "今天好累，你们那边怎么样？",
                json!({"user_timezone": "Not/AZone"}),
            ),
            line(
                "在吗",
                json!({"user_language": "ja", "user_timezone": "Asia/Taipei"}),
            ),
            line(
                "在吗",
                json!({"user_language": "en", "user_timezone": "Asia/Tokyo"}),
            ),
        ];
        assert_eq!(
            UserVoice::of(&lines),
            UserVoice {
                timezone: Some(chrono_tz::Asia::Taipei),
                language: Some("ja".into()),
            }
        );
        assert_eq!(
            UserVoice::of(&lines[..1]).language.as_deref(),
            Some("Simplified Chinese")
        );
        assert_eq!(UserVoice::of(&[]), UserVoice::default());
    }

    #[test]
    fn an_actions_text_is_not_read() {
        let action = line(
            "I would like to give you this bunch of flowers, I hope you like them",
            json!({"action": {"type": "give"}}),
        );
        assert_eq!(UserVoice::of(std::slice::from_ref(&action)).language, None);
        let said = line("今天好累，你们那边怎么样？", serde_json::Value::Null);
        assert_eq!(
            UserVoice::of(&[action, said]).language.as_deref(),
            Some("Simplified Chinese")
        );
    }

    #[test]
    fn local_carries_the_offset() {
        let at = "2026-12-31T16:30:00Z".parse().unwrap();
        let taipei = UserVoice {
            timezone: Some(chrono_tz::Asia::Taipei),
            language: None,
        };
        assert_eq!(taipei.local(at), "2027-01-01T00:30:00+08:00");
        assert_eq!(UserVoice::default().local(at), "2026-12-31T16:30:00+00:00");
    }
}
