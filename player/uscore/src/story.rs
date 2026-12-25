// SPDX-License-Identifier: GPL-3.0-or-later
//! Scenario files: rows with a keyword and lists of strings, numbers and switches.

use serde::Deserialize;
use std::collections::HashMap;

/// The languages of the script, in the order of its text columns.
pub const LANGUAGES: [&str; 3] = ["中文", "English", "日本語"];

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Condition {
    pub flag: Option<String>,
    pub variable_name: Option<String>,
    pub operator: Option<String>,
    pub value: Option<f32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Row {
    pub block: Option<String>,
    #[serde(rename = "ID")]
    pub id: i64,
    pub keyword: String,
    #[serde(default, rename = "ParamStrings")]
    strings: Option<Vec<Option<String>>>,
    #[serde(default, rename = "ParamFloats")]
    floats: Option<Vec<f32>>,
    #[serde(default, rename = "ParamBools")]
    bools: Option<Vec<bool>>,
    pub jump: Option<String>,
    pub condition: Option<Condition>,
}

impl Row {
    /// A string, or "" where the row has none.
    pub fn s(&self, i: usize) -> &str {
        self.strings.as_ref().and_then(|v| v.get(i)?.as_deref()).unwrap_or("")
    }
    pub fn f(&self, i: usize, or: f32) -> f32 {
        self.float(i).unwrap_or(or)
    }
    pub fn float(&self, i: usize) -> Option<f32> {
        self.floats.as_ref()?.get(i).copied()
    }
    pub fn floats(&self) -> usize {
        self.floats.as_ref().map_or(0, Vec::len)
    }
    pub fn b(&self, i: usize, or: bool) -> bool {
        self.bools.as_ref().and_then(|v| v.get(i).copied()).unwrap_or(or)
    }
    pub fn xyz(&self, or: [f32; 3]) -> [f32; 3] {
        [self.f(0, or[0]), self.f(1, or[1]), self.f(2, or[2])]
    }
    /// The three languages' texts that start at column `i`.
    pub fn texts(&self, i: usize) -> [String; 3] {
        [0, 1, 2].map(|k| self.s(i + k).to_string())
    }
}

#[derive(Debug)]
pub struct Scenario {
    pub rows: Vec<Row>,
    /// Block name -> its head row.
    pub blocks: HashMap<String, usize>,
}

impl Scenario {
    pub fn load(json: &[u8]) -> Result<Scenario, String> {
        let rows: Vec<Row> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let mut blocks = HashMap::new();
        for (i, r) in rows.iter().enumerate().filter(|(_, r)| r.keyword == "區塊") {
            if let Some(b) = &r.block {
                blocks.entry(b.clone()).or_insert(i);
            }
        }
        Ok(Scenario { rows, blocks })
    }
}

/// What a story remembers in names and numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Memory {
    pub flags: std::collections::BTreeSet<String>,
    pub numbers: std::collections::BTreeMap<String, f32>,
}

impl Memory {
    pub fn meets(&self, c: Option<&Condition>) -> bool {
        let Some(c) = c else { return true };
        if c.flag.as_ref().is_some_and(|f| !f.is_empty() && !self.has(f)) {
            return false;
        }
        let Some(name) = c.variable_name.as_ref().filter(|n| !n.is_empty()) else { return true };
        let (have, want) = (self.numbers.get(name).copied().unwrap_or(0.0), c.value.unwrap_or(0.0));
        match c.operator.as_deref().unwrap_or("==") {
            "==" | "=" => have == want,
            "!=" => have != want,
            ">" => have > want,
            ">=" => have >= want,
            "<" => have < want,
            "<=" => have <= want,
            _ => false,
        }
    }
    /// The patch's flag is written in any case.
    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag) || (flag.eq_ignore_ascii_case("Patch") && self.flags.contains("Patch"))
    }
}

/// One of the string tables: key -> the three languages' texts.
pub type Table = HashMap<String, [String; 3]>;

pub fn table(json: &[u8]) -> Result<Table, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Line {
        key: String,
        localization_strings: Vec<String>,
    }
    let lines: Vec<Line> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    Ok(lines
        .into_iter()
        .map(|l| {
            let mut t = l.localization_strings.into_iter();
            (l.key, [(); 3].map(|_| t.next().unwrap_or_default()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_blocks() {
        let s = Scenario::load(
            r#"[{"Block":"A","ID":1,"Keyword":"區塊","ParamStrings":[],"ParamFloats":[],"ParamBools":[true],"Jump":null,"Condition":null},
                {"Block":null,"ID":2,"Keyword":"跳轉","ParamStrings":["區塊",null],"ParamFloats":null,"ParamBools":null,"Jump":"A","Condition":{"Flag":"Patch"}}]"#
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(s.blocks["A"], 0);
        let r = &s.rows[1];
        assert_eq!((r.s(0), r.s(1), r.f(0, 2.0), r.b(0, true)), ("區塊", "", 2.0, true));
        let mut m = Memory::default();
        assert!(!m.meets(r.condition.as_ref()));
        m.flags.insert("Patch".into());
        assert!(m.meets(r.condition.as_ref()));
    }
}
