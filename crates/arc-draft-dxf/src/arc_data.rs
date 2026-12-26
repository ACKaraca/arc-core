//! What the format has no place for: extended data of the application [`APP`] on the record that comes
//! closest. Each string is `key=value`; a string that starts with `+` continues the one before it.
//! A value that restates what the file shows carries the check sum of the shown text, so that a text
//! another program changed wins over it.

use arc_io_dxf::Group;
use arc_io_dxf::model::XData;

/// The registered application name.
pub(crate) const APP: &str = "ARC_DRAFT";

/// The most bytes of one string; the format allows 255.
const CHUNK: usize = 240;
/// The most bytes the values of one record take; the format allows 16 KiB for all applications.
const MAX_BYTES: usize = 12_000;

/// The values of one record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ArcData(Vec<(String, String)>);

impl ArcData {
    pub(crate) fn push(&mut self, key: &str, value: String) {
        self.0.push((key.to_owned(), value));
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        let of_key = self.0.iter().find(|(k, _)| k == key);
        of_key.map(|(_, v)| v.as_str())
    }

    pub(crate) fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        let of_key = self.0.iter().filter(move |(k, _)| k == key);
        of_key.map(|(_, v)| v.as_str())
    }

    pub(crate) fn number(&self, key: &str) -> Option<f64> {
        self.get(key)?.parse().ok().filter(|v: &f64| v.is_finite())
    }

    /// Takes the values out of the extended data of a record.
    pub(crate) fn take(xdata: &mut Vec<XData>) -> Self {
        let mut strings: Vec<String> = Vec::new();
        xdata.retain(|x| {
            if x.app != APP {
                return true;
            }
            for text in x.groups.iter().filter_map(Group::as_text) {
                match (text.strip_prefix('+'), strings.last_mut()) {
                    (Some(rest), Some(last)) => last.push_str(rest),
                    _ => strings.push(text.to_owned()),
                }
            }
            false
        });
        let pairs = strings.iter().filter_map(|s| s.split_once('='));
        Self(pairs.map(|(k, v)| (k.to_owned(), v.to_owned())).collect())
    }

    /// The extended data that holds the values, and whether all of them fit.
    pub(crate) fn xdata(&self) -> (Option<XData>, bool) {
        let mut groups = Vec::new();
        let (mut size, mut whole) = (0, true);
        for (key, value) in &self.0 {
            let text = format!("{key}={value}");
            size += text.len() + 4;
            if size > MAX_BYTES || text.chars().any(char::is_control) {
                whole = false;
                continue;
            }
            let mut rest = text.as_str();
            let mut mark = "";
            while !rest.is_empty() {
                let (part, next) = rest.split_at(rest.floor_char_boundary(CHUNK));
                groups.push(Group::text(1000, format!("{mark}{part}")));
                (rest, mark) = (next, "+");
            }
        }
        let xdata = (!groups.is_empty()).then(|| XData {
            app: APP.to_owned(),
            groups,
        });
        (xdata, whole)
    }
}

/// The check sum of a shown text (32-bit FNV-1a) in hexadecimal.
pub(crate) fn check(text: &str) -> String {
    let sum = text.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{sum:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_values_are_split_and_come_back() {
        let mut data = ArcData::default();
        data.push("formula", format!("={}", "ü+1".repeat(300)));
        data.push("kind", "arc_length".to_owned());
        let (xdata, whole) = data.xdata();
        let mut all = vec![
            XData {
                app: "OTHER".to_owned(),
                groups: vec![Group::text(1000, "a=b")],
            },
            xdata.unwrap(),
        ];
        assert!(whole);
        let longest = all
            .iter()
            .flat_map(|x| &x.groups)
            .filter_map(Group::as_text);
        assert!(longest.map(str::len).max().unwrap() <= 255);
        assert_eq!(ArcData::take(&mut all), data);
        assert_eq!(all.len(), 1);
    }
}
