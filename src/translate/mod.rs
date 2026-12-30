//! The Translator tab: a short text in, the same in another language out,
//! through MyMemory (<https://mymemory.translated.net>): free and without a
//! key. It keeps what it is sent, so nothing goes out until Enter or the
//! button, and the tab is off until it is switched on.

pub mod panel;

use crate::events::{AppEvent, EventSender};
use crate::i18n::Lang;
use crate::log;
use crate::net::{Net, url_encode};

/// The most one request takes, in UTF-8 bytes (MyMemory's own limit).
pub const MOST_BYTES: usize = 500;

/// The languages to translate into: the code sent, and the one shown.
pub const TARGETS: [(&str, &str); 15] = [
    ("en", "EN"),
    ("pl", "PL"),
    ("de", "DE"),
    ("fr", "FR"),
    ("es", "ES"),
    ("it", "IT"),
    ("pt-BR", "PT"),
    ("ru", "RU"),
    ("uk", "UK"),
    ("tr", "TR"),
    ("zh-CN", "ZH"),
    ("ja", "JA"),
    ("ko", "KO"),
    ("vi", "VI"),
    ("hi", "HI"),
];

/// The target one starts with: the island's own language.
pub fn usual_target(lang: Lang) -> &'static str {
    TARGETS.iter().map(|t| t.0).find(|c| *c == lang.code()).unwrap_or("en")
}

/// Why there is no translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Today's free characters are used up.
    Limit,
    Failed,
}

fn url(text: &str, to: &str) -> String {
    format!("https://api.mymemory.translated.net/get?q={}&langpair=autodetect%7C{}", url_encode(text), url_encode(to))
}

/// MyMemory writes a few signs as web pages do.
fn plain(s: &str) -> String {
    s.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// What the answer to `asked` says.
fn read(asked: &str, v: &serde_json::Value) -> Result<String, Trouble> {
    let status = v["responseStatus"].as_u64().or_else(|| v["responseStatus"].as_str()?.parse().ok());
    let text = v["responseData"]["translatedText"].as_str().unwrap_or("");
    match status {
        Some(200) if !text.is_empty() => Ok(plain(text)),
        // Already in that language.
        _ if text.contains("TWO DISTINCT LANGUAGES") => Ok(asked.to_string()),
        Some(429) => Err(Trouble::Limit),
        _ if text.contains("MYMEMORY WARNING") => Err(Trouble::Limit),
        _ => Err(Trouble::Failed),
    }
}

/// Asks in the background; `AppEvent::Translated` brings the answer, with `run`.
pub fn fetch(run: u64, text: String, to: &'static str, tx: EventSender) {
    crate::net::spawn("translate", move || {
        let answer = Net::new().and_then(|n| n.json_sure(&url(&text, to)));
        let answer = match answer {
            Ok(Some(v)) => read(&text, &v),
            Ok(None) => Err(Trouble::Failed),
            Err(e) => {
                // Never the text: only that it failed, and how.
                log::debug(&format!("translating failed: {:#010x}", e.code().0));
                Err(if e.message().contains("429") { Trouble::Limit } else { Trouble::Failed })
            }
        };
        tx.send(AppEvent::Translated { run, answer });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(json: &str) -> Result<String, Trouble> {
        read("Cześć", &serde_json::from_str(json).unwrap())
    }

    #[test]
    fn answers_are_read() {
        assert_eq!(answer(r#"{"responseStatus":200,"responseData":{"translatedText":"It&#39;s me &amp; you"}}"#), Ok("It's me & you".into()));
        assert_eq!(answer(r#"{"responseStatus":"403","responseData":{"translatedText":"PLEASE SELECT TWO DISTINCT LANGUAGES"}}"#), Ok("Cześć".into()));
        assert_eq!(answer(r#"{"responseStatus":429,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}}"#), Err(Trouble::Limit));
        assert_eq!(answer(r#"{"responseStatus":500}"#), Err(Trouble::Failed));
    }

    #[test]
    fn what_is_sent_is_encoded() {
        assert_eq!(url("a&b c", "pt-BR"), "https://api.mymemory.translated.net/get?q=a%26b%20c&langpair=autodetect%7Cpt-BR");
    }

    #[test]
    #[ignore = "asks MyMemory"]
    fn live_translation() {
        let v = Net::new().unwrap().json_sure(&url("Where is the train station?", "pl")).unwrap().unwrap();
        let got = read("", &v).unwrap();
        println!("{got}");
        assert!(got.to_lowercase().contains("stacja") || got.to_lowercase().contains("dworzec"), "{got}");
    }

    #[test]
    fn it_starts_in_the_islands_language() {
        assert_eq!((usual_target(Lang::Pl), usual_target(Lang::En)), ("pl", "en"));
    }
}
