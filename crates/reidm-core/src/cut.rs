//! Only a part of a video: from one moment to another.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

/// A part of a video: from one moment, or its beginning, to another, or its end.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Part {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Moment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Moment>,
    /// Cut exactly there, which makes the part anew: slow, and a little worse. Otherwise nothing is made
    /// anew, and the part may begin some seconds early, at the last whole picture before `from`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

impl Part {
    /// The part between two times as somebody typed them, either of which may be empty; `None` when both are.
    pub fn typed(from: &str, to: &str, exact: bool) -> Result<Option<Part>> {
        let moment = |s: &str| (!s.trim().is_empty()).then(|| s.parse::<Moment>()).transpose();
        let p = Part { from: moment(from)?, to: moment(to)?, exact };
        if p.from.is_none() && p.to.is_none() {
            return Ok(None);
        }
        p.check()?;
        Ok(Some(p))
    }

    pub(crate) fn check(&self) -> Result<()> {
        match (self.from.unwrap_or_default(), self.to) {
            (_, None) if self.from.is_none() => bail!("say where the part begins (from), where it ends (to), or both"),
            (from, Some(to)) if to <= from => bail!("the part has to end after it begins: {to} is not after {from}"),
            _ => Ok(()),
        }
    }

    /// yt-dlp's name for it (`--download-sections`).
    pub(crate) fn section(&self) -> String {
        let secs = |m: Moment| format!("{}.{:03}", m.0 / 1000, m.0 % 1000);
        format!("*{}-{}", secs(self.from.unwrap_or_default()), self.to.map_or("inf".into(), secs))
    }

    /// What its file's name ends with, so that it isn't taken for the whole video: `1.20-3.05`.
    pub(crate) fn label(&self) -> String {
        let at = |m: Moment| m.to_string().replace(':', ".");
        format!("{}-{}", at(self.from.unwrap_or_default()), self.to.map_or("end".into(), at))
    }
}

/// A moment in a video, in thousandths of a second. As text `1:20`, `1:02:03.5` or `80`; a number is seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub u64);

impl std::str::FromStr for Moment {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Moment> {
        let wrong = || anyhow!("not a time in a video, such as 1:20, 1:02:03 or 80 (seconds): {s:?}");
        let digits = |p: &str| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit());
        let (whole, rest) = s.trim().split_once('.').unwrap_or((s.trim(), "0"));
        let parts: Vec<&str> = whole.split(':').collect();
        if parts.len() > 3 || !parts.iter().all(|p| digits(p)) || !digits(rest) {
            return Err(wrong());
        }
        let mut secs = 0;
        for (i, p) in parts.iter().enumerate() {
            let n: u64 = p.parse()?;
            // `1:75` and `1:5` are slips; `90:00` is what players write.
            if i > 0 && (n > 59 || p.len() != 2) {
                return Err(wrong());
            }
            secs = secs * 60 + n;
        }
        let ms: u64 = format!("{rest:0<3}")[..3].parse()?;
        Ok(Moment(secs * 1000 + ms))
    }
}

impl std::fmt::Display for Moment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (s, ms) = (self.0 / 1000, self.0 % 1000);
        if s >= 3600 {
            write!(f, "{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)?;
        } else {
            write!(f, "{}:{:02}", s / 60, s % 60)?;
        }
        if ms > 0 {
            write!(f, ".{}", format!("{ms:03}").trim_end_matches('0'))?;
        }
        Ok(())
    }
}

impl Serialize for Moment {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Moment {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Moment, D::Error> {
        use serde::de::Error;
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) => s.parse().map_err(D::Error::custom),
            serde_json::Value::Number(n) if n.as_f64().is_some_and(|v| (0.0..1e9).contains(&v)) => Ok(Moment((n.as_f64().unwrap_or(0.0) * 1000.0).round() as u64)),
            v => Err(D::Error::custom(format!("not a time in a video, such as \"1:20\" or 80 (seconds): {v}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_players_write_them_and_nothing_else_is() {
        for (s, ms, shown) in [("80", 80_000, "1:20"), (" 1:20 ", 80_000, "1:20"), ("1:02:03.5", 3_723_500, "1:02:03.5"), ("90:00", 5_400_000, "1:30:00"), ("0", 0, "0:00"), ("0:07.0625", 7_062, "0:07.062")] {
            let m: Moment = s.parse().unwrap();
            assert_eq!((m.0, m.to_string().as_str()), (ms, shown), "{s:?}");
            assert_eq!(m.to_string().parse::<Moment>().unwrap(), m, "read back");
        }
        for bad in ["", ":", "1:", "1:75", "1:5", "-1", "1:20-3:00", "inf", "1.", "1.2.3", "1:2:3:4", "٣", "80s", "1 0", "9999999"] {
            assert!(bad.parse::<Moment>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_part_begins_before_it_ends() {
        let p = Part::typed("1:20", "3:05", false).unwrap().unwrap();
        assert_eq!((p.section().as_str(), p.label().as_str()), ("*80.000-185.000", "1.20-3.05"));
        assert_eq!(Part::typed("35", "", false).unwrap().unwrap().section(), "*35.000-inf");
        let p = Part::typed("", "1:00:00", true).unwrap().unwrap();
        assert_eq!((p.section().as_str(), p.label().as_str()), ("*0.000-3600.000", "0.00-1.00.00"));
        assert_eq!(Part::typed(" ", "", true).unwrap(), None);
        for (from, to) in [("3:05", "1:20"), ("5", "5"), ("", "0"), ("x", "5")] {
            assert!(Part::typed(from, to, false).is_err(), "{from:?} to {to:?}");
        }
        let read = |v| serde_json::from_value::<Part>(v);
        let p = read(serde_json::json!({ "from": 80, "to": "3:05" })).unwrap();
        assert_eq!(serde_json::to_value(p).unwrap(), serde_json::json!({ "from": "1:20", "to": "3:05" }));
        assert!(read(serde_json::json!({ "from": -1 })).is_err() && read(serde_json::json!({ "from": "*1" })).is_err());
        assert!(Part::default().check().is_err());
    }
}
