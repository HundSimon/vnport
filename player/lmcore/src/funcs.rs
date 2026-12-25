// SPDX-License-Identifier: GPL-3.0-or-later
//! LiveMaker built-in functions.

use crate::compo::{self, CompoKind};
use crate::engine::{binop, key, split_names, Engine};
use crate::script::{OpKind, Operand};
use crate::value::{Value, Var, VType};

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

/// Delphi Copy(s, index1, count) on characters.
fn copy(s: &str, start: i64, count: i64) -> String {
    let c = chars(s);
    let st = (start.max(1) - 1) as usize;
    if st >= c.len() || count <= 0 {
        return String::new();
    }
    let en = (st + count as usize).min(c.len());
    c[st..en].iter().collect()
}

fn var_name(o: Option<&Operand>, e: &mut Engine, t: Option<usize>) -> String {
    match o {
        Some(Operand::Var(n)) => {
            // A temp holding a DimTo reference names the array itself.
            n.to_string()
        }
        Some(Operand::Lit(v)) => v.to_str().to_string(),
        None => {
            let _ = (e, t);
            String::new()
        }
    }
}

fn arg(e: &mut Engine, t: Option<usize>, a: &[Operand], i: usize) -> Value {
    match a.get(i) {
        Some(o) => e.operand(t, o),
        None => Value::str(""),
    }
}

fn arr_var_exists(e: &mut Engine, t: Option<usize>, name: &str) -> bool {
    key(name) == "@PARAMSTR" || e.var_mut(t, name).map(|v| v.array.is_some()).unwrap_or(false)
}

fn menu_index(e: &mut Engine, menu: &str, item: &Value) -> Option<usize> {
    let c = e.compos.get(menu)?;
    let m = c.menu.as_ref()?;
    if let Value::Str(s) = item {
        if let Some(i) = m.items.iter().position(|x| x.text == **s) {
            return Some(i);
        }
        if s.trim().parse::<i64>().is_err() {
            return None;
        }
    }
    let i = item.to_int();
    if i >= 0 && (i as usize) < m.items.len() {
        Some(i as usize)
    } else {
        None
    }
}

pub fn call(e: &mut Engine, t: Option<usize>, f: &str, a: &[Operand]) -> Value {
    match f {
        "GetProp" => {
            let o = arg(e, t, a, 0).to_str();
            let p = arg(e, t, a, 1).to_int();
            compo::get_prop(e, &o, (p + 1) as u16)
        }
        "SetProp" => {
            let o = arg(e, t, a, 0).to_str();
            let p = arg(e, t, a, 1).to_int();
            let v = arg(e, t, a, 2);
            compo::set_prop(e, &o, (p + 1) as u16, v);
            Value::Bool(true)
        }
        "Not" => Value::Bool(!arg(e, t, a, 0).to_bool()),
        "Exists" => {
            let n = arg(e, t, a, 0).to_str();
            Value::Bool(e.compos.exists(&n) || e.cabinets.contains_key(&key(&n)) || e.compos.motion_exists(&n))
        }
        "InPrimary" => {
            let n = arg(e, t, a, 0).to_str();
            Value::Bool(e.compos.exists(&n) && !e.compos.in_cabinet(&n) && !e.compos.on_back(&n))
        }
        "InCabinet" => {
            let n = arg(e, t, a, 0).to_str();
            Value::Bool(e.compos.in_cabinet(&n))
        }
        "AddDelimiter" => {
            let d = arg(e, t, a, 0).to_str();
            let s = arg(e, t, a, 1).to_str();
            if s.is_empty() || s.ends_with(&*d) {
                Value::Str(s)
            } else {
                Value::string(format!("{s}{d}"))
            }
        }
        "IsDelimiter" => {
            let d = arg(e, t, a, 0).to_str();
            let s = arg(e, t, a, 1).to_str();
            let i = arg(e, t, a, 2).to_int();
            let c = chars(&s);
            Value::Bool(i >= 1 && (i as usize) <= c.len() && d.contains(c[i as usize - 1]))
        }
        "GetArraySize" => {
            let n = var_name(a.first(), e, t);
            Value::Int(e.get_array(t, &n).len() as i64)
        }
        "StringToArray" => {
            let s = arg(e, t, a, 0).to_str();
            let n = var_name(a.get(1), e, t);
            let d = if a.len() > 2 { arg(e, t, a, 2).to_str().to_string() } else { "\r\n".to_string() };
            // An empty string splits to one empty entry: scene replay looks
            // up its background with IndexOfStr(StringToArray(''), '') == 0.
            let parts: Vec<Value> = if s.is_empty() {
                vec![Value::str("")]
            } else {
                let s = s.strip_suffix(d.as_str()).unwrap_or(&s);
                s.split(d.as_str()).map(Value::str).collect()
            };
            let len = parts.len();
            e.set_array(t, &n, parts);
            Value::Int(len as i64)
        }
        "ArrayToString" => {
            let n = var_name(a.first(), e, t);
            let d = if a.len() > 1 { arg(e, t, a, 1).to_str().to_string() } else { "\r\n".to_string() };
            let arr = e.get_array(t, &n);
            Value::string(arr.iter().map(|v| v.to_str().to_string()).collect::<Vec<_>>().join(&d))
        }
        "AddArray" => {
            let n = var_name(a.first(), e, t);
            let mut arr = e.get_array(t, &n);
            let src_is_arr = matches!(a.get(1), Some(Operand::Var(v)) if arr_var_exists(e, t, v));
            if src_is_arr {
                let sn = var_name(a.get(1), e, t);
                arr.extend(e.get_array(t, &sn));
            } else {
                arr.push(arg(e, t, a, 1));
            }
            let len = arr.len();
            e.set_array(t, &n, arr);
            Value::Int(len as i64)
        }
        "SetArray" => {
            let n = var_name(a.first(), e, t);
            let sz = arg(e, t, a, 1).to_int().max(0) as usize;
            if key(&n) == "@RESULT" {
                if let Some(ti) = t {
                    let f = e.threads[ti].frames.last_mut().unwrap();
                    f.result.array = Some(vec![Value::str(""); sz]);
                }
                return Value::Int(sz as i64);
            }
            let mut arr = e.get_array(t, &n);
            let def = e.var_mut(t, &n).map(|v| v.ty.default_value()).unwrap_or_default();
            arr.resize(sz, def);
            e.set_array(t, &n, arr);
            Value::Int(sz as i64)
        }
        "CopyArray" | "CopyMem" => {
            let d = var_name(a.first(), e, t);
            let s = var_name(a.get(1), e, t);
            let arr = e.get_array(t, &s);
            if f == "CopyMem" && !arr_var_exists(e, t, &s) {
                let v = e.get_var(t, &s);
                e.set_var(t, &d, v);
            } else {
                e.set_array(t, &d, arr);
            }
            Value::Bool(true)
        }
        "FillMem" => {
            let n = var_name(a.first(), e, t);
            let v = arg(e, t, a, 1);
            let arr = e.get_array(t, &n);
            let len = arr.len();
            e.set_array(t, &n, vec![v; len]);
            Value::Bool(true)
        }
        "TrimArray" => {
            let n = var_name(a.first(), e, t);
            let arr: Vec<Value> = e.get_array(t, &n).into_iter().filter(|v| !v.to_str().is_empty()).collect();
            let len = arr.len();
            e.set_array(t, &n, arr);
            Value::Int(len as i64)
        }
        "DeleteArray" => {
            let n = var_name(a.first(), e, t);
            let i = arg(e, t, a, 1).to_int().max(0) as usize;
            let c = arg(e, t, a, 2).to_int().max(0) as usize;
            let mut arr = e.get_array(t, &n);
            if i < arr.len() {
                let en = (i + c).min(arr.len());
                arr.drain(i..en);
            }
            let len = arr.len();
            e.set_array(t, &n, arr);
            Value::Int(len as i64)
        }
        "IndexOfStr" => {
            let n = var_name(a.first(), e, t);
            let s = arg(e, t, a, 1).to_str();
            let start = if a.len() > 2 { arg(e, t, a, 2).to_int().max(0) as usize } else { 0 };
            let arr = e.get_array(t, &n);
            Value::Int(arr.iter().enumerate().skip(start).find(|(_, v)| *v.to_str() == *s).map(|(i, _)| i as i64).unwrap_or(-1))
        }
        "Max" => {
            let x = arg(e, t, a, 0);
            let y = arg(e, t, a, 1);
            if crate::engine::compare(&x, &y) == std::cmp::Ordering::Less {
                y
            } else {
                x
            }
        }
        "Min" => {
            let x = arg(e, t, a, 0);
            let y = arg(e, t, a, 1);
            if crate::engine::compare(&x, &y) == std::cmp::Ordering::Greater {
                y
            } else {
                x
            }
        }
        "Length" | "JLength" => Value::Int(arg(e, t, a, 0).to_str().chars().count() as i64),
        "Copy" | "JCopy" => {
            let s = arg(e, t, a, 0).to_str();
            let st = arg(e, t, a, 1).to_int();
            let n = arg(e, t, a, 2).to_int();
            Value::string(copy(&s, st, n))
        }
        "Delete" => {
            let n = var_name(a.first(), e, t);
            let s = e.get_var(t, &n).to_str().to_string();
            let st = arg(e, t, a, 1).to_int();
            let cnt = arg(e, t, a, 2).to_int();
            let c = chars(&s);
            let i = (st.max(1) - 1) as usize;
            let out: String = if i < c.len() {
                let en = (i + cnt.max(0) as usize).min(c.len());
                c[..i].iter().chain(c[en..].iter()).collect()
            } else {
                s.clone()
            };
            e.set_var(t, &n, Value::string(out.clone()));
            Value::string(out)
        }
        "Pos" => {
            let sub = arg(e, t, a, 0).to_str();
            let s = arg(e, t, a, 1).to_str();
            match s.find(&*sub) {
                Some(b) if !sub.is_empty() => Value::Int(s[..b].chars().count() as i64 + 1),
                _ => Value::Int(0),
            }
        }
        "VarExists" => {
            let n = arg(e, t, a, 0).to_str();
            Value::Bool(e.var_exists(t, &n))
        }
        "Int" => {
            let v = arg(e, t, a, 0);
            Value::Int(match v {
                Value::Float(f) => f.trunc() as i64,
                Value::Str(ref s) => s.trim().parse::<f64>().map(|f| f.trunc() as i64).unwrap_or(0),
                other => other.to_int(),
            })
        }
        "Float" => Value::Float(arg(e, t, a, 0).to_float()),
        "IntToStr" => {
            let v = arg(e, t, a, 0).to_int();
            let w = if a.len() > 1 { arg(e, t, a, 1).to_int().max(0) as usize } else { 0 };
            Value::string(format!("{v:0w$}"))
        }
        "StrToIntDef" => {
            let s = arg(e, t, a, 0).to_str();
            let d = arg(e, t, a, 1).to_int();
            Value::Int(s.trim().parse::<i64>().unwrap_or(d))
        }
        "UpperCase" => Value::string(arg(e, t, a, 0).to_str().to_ascii_uppercase()),
        "Trim" => Value::string(arg(e, t, a, 0).to_str().trim().to_string()),
        "FixStr" | "AssignTemp" => arg(e, t, a, 0),
        "CompareText" => {
            let x = arg(e, t, a, 0).to_str().to_ascii_uppercase();
            let y = arg(e, t, a, 1).to_str().to_ascii_uppercase();
            Value::Int(match x.cmp(&y) {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
                _ => 1,
            })
        }
        "StringOfChar" => {
            let c = arg(e, t, a, 0).to_str();
            let n = arg(e, t, a, 1).to_int().max(0) as usize;
            Value::string(c.chars().next().map(|ch| ch.to_string().repeat(n)).unwrap_or_default())
        }
        "Chr" => Value::string(char::from_u32(arg(e, t, a, 0).to_int() as u32).map(|c| c.to_string()).unwrap_or_default()),
        "Ord" => Value::Int(arg(e, t, a, 0).to_str().chars().next().map(|c| c as i64).unwrap_or(0)),
        "StringReplace" => {
            let s = arg(e, t, a, 0).to_str();
            let o = arg(e, t, a, 1).to_str();
            let n = arg(e, t, a, 2).to_str();
            let flags = arg(e, t, a, 3).to_int();
            if o.is_empty() {
                return Value::Str(s);
            }
            Value::string(if flags & 1 != 0 { s.replace(&*o, &n) } else { s.replacen(&*o, &n, 1) })
        }
        "ExtractFileExt" => {
            let s = arg(e, t, a, 0).to_str();
            let base = s.rsplit(['\\', '/']).next().unwrap_or("");
            Value::string(base.rfind('.').map(|i| base[i..].to_string()).unwrap_or_default())
        }
        "ExtractFileName" => {
            let s = arg(e, t, a, 0).to_str();
            Value::string(s.rsplit(['\\', '/']).next().unwrap_or("").to_string())
        }
        "ChangeFileExt" => {
            let s = arg(e, t, a, 0).to_str().to_string();
            let x = arg(e, t, a, 1).to_str();
            let cut = s.rfind('.').filter(|i| !s[*i..].contains(['\\', '/'])).unwrap_or(s.len());
            Value::string(format!("{}{}", &s[..cut], x))
        }
        "FileExists" => {
            let s = arg(e, t, a, 0).to_str();
            let n = crate::pak::norm(&s);
            // Preview menus (.lpm) are packed converted, as name.lpm.json.
            Value::Bool(e.game.images.contains_key(&n) || e.host.exists(&n) || e.host.exists(&format!("{n}.json")))
        }
        "CopyFile" => {
            // Only image copies are meaningful here: a mem: screenshot kept
            // as a save: thumbnail.
            let from = crate::pak::norm(&arg(e, t, a, 0).to_str());
            let to = crate::pak::norm(&arg(e, t, a, 1).to_str());
            match e.game.images.get(&from).copied() {
                Some(size) if from.starts_with("mem:") && to.starts_with("save:") && size.0 > 0 && size.1 > 0 => {
                    e.game.images.insert(to.clone(), size);
                    e.image_copies.push((from, to));
                    Value::Bool(true)
                }
                _ => Value::Bool(false),
            }
        }
        "SetWallPaper" => Value::Bool(false),
        "OpenUrl" => {
            let u = arg(e, t, a, 0).to_str().to_string();
            e.urls.push(u);
            Value::Bool(true)
        }
        "Random" => {
            let n = arg(e, t, a, 0).to_int().max(1);
            e.rng ^= e.rng << 13;
            e.rng ^= e.rng >> 7;
            e.rng ^= e.rng << 17;
            Value::Int((e.rng % n as u64) as i64)
        }
        "ListCompo" => {
            let n = var_name(a.first(), e, t);
            let ty = if a.len() > 1 { arg(e, t, a, 1).to_int() } else { 0 };
            let parent = if a.len() > 2 { arg(e, t, a, 2).to_str().to_string() } else { String::new() };
            let rec = if a.len() > 3 { arg(e, t, a, 3).to_bool() } else { false };
            let list = list_compo(e, ty, &parent, rec);
            let len = list.len();
            e.set_array(t, &n, list.into_iter().map(Value::string).collect());
            Value::Int(len as i64)
        }
        "ToScreenX" | "ToScreenY" => {
            let o = arg(e, t, a, 0).to_str();
            let v = arg(e, t, a, 1).to_float();
            let (x, y) = e.compos.abs_pos(&o);
            Value::Int((if f == "ToScreenX" { x } else { y } as f64 + v) as i64)
        }
        "SetCheck" | "SetEnabled" | "SetVisible" | "SetSelected" => {
            let m = arg(e, t, a, 0).to_str();
            let it = arg(e, t, a, 1);
            let v = arg(e, t, a, 2).to_bool();
            if let Some(i) = menu_index(e, &m, &it) {
                let c = e.compos.get_mut(&m).unwrap();
                let item = &mut c.menu.as_mut().unwrap().items[i];
                match f {
                    "SetCheck" => item.checked = v,
                    "SetEnabled" => item.enabled = v,
                    "SetVisible" => item.visible = v,
                    _ => item.selected = v,
                }
                e.dirty = true;
            }
            Value::Bool(true)
        }
        "GetSelected" | "GetEnabled" | "GetVisible" | "GetGroupIndex" | "GetItem" => {
            let m = arg(e, t, a, 0).to_str();
            let it = arg(e, t, a, 1);
            match menu_index(e, &m, &it) {
                Some(i) => {
                    let item = e.compos.get(&m).unwrap().menu.as_ref().unwrap().items[i].clone();
                    match f {
                        "GetSelected" => Value::Bool(item.selected),
                        "GetEnabled" => Value::Bool(item.enabled),
                        "GetVisible" => Value::Bool(item.visible),
                        "GetGroupIndex" => Value::Int(item.group),
                        _ => Value::string(item.text),
                    }
                }
                None => match f {
                    "GetItem" => Value::str(""),
                    "GetGroupIndex" => Value::Int(0),
                    _ => Value::Bool(false),
                },
            }
        }
        "IndexOfMenu" => {
            let m = arg(e, t, a, 0).to_str();
            let s = arg(e, t, a, 1).to_str();
            let i = e.compos.get(&m).and_then(|c| c.menu.as_ref()).and_then(|mm| mm.items.iter().position(|x| x.text == *s));
            Value::Int(i.map(|i| i as i64).unwrap_or(-1))
        }
        "SaveScreen" => {
            let name = arg(e, t, a, 0).to_str().to_string();
            let w = if a.len() > 1 { arg(e, t, a, 1).to_int() as i32 } else { e.game.width };
            let h = if a.len() > 2 { arg(e, t, a, 2).to_int() as i32 } else { e.game.height };
            let k = crate::pak::norm(&name);
            if w <= 0 || h <= 0 {
                // All three games ask for a 0x0 save thumbnail, which turns
                // the thumbnail off: keep an empty image.
                e.game.images.insert(k, (0, 0, 1));
                return Value::Bool(true);
            }
            e.game.images.insert(k.clone(), (w, h, 1));
            e.screenshots.push((k, w, h));
            Value::Bool(true)
        }
        "GetHistoryCount" => {
            let b = arg(e, t, a, 0).to_str().to_string();
            Value::Int(crate::text::hist_count(e, &b))
        }
        "SetHistoryMaxCount" => Value::Bool(true),
        "GetSaveCaption" => {
            let i = arg(e, t, a, 0).to_int();
            Value::string(e.save_captions.get(&i).cloned().unwrap_or_default())
        }
        "LoadTextFile" => {
            let n = var_name(a.first(), e, t);
            let p = crate::pak::norm(&arg(e, t, a, 1).to_str());
            let txt = e.host.read(&p).map(|d| String::from_utf8_lossy(&d).into_owned());
            match txt {
                Some(s) => {
                    let s = s.replace("\r\n", "\n");
                    let lines: Vec<Value> = s.split('\n').map(|l| Value::str(l)).collect();
                    let mut lines = lines;
                    while lines.last().map(|v| v.to_str().is_empty()).unwrap_or(false) {
                        lines.pop();
                    }
                    e.set_array(t, &n, lines);
                    Value::Bool(true)
                }
                None => Value::Bool(false),
            }
        }
        "GetDisplayMode" => {
            let w = e.game.width as i64;
            let h = e.game.height as i64;
            for (i, v) in [(1usize, Value::Int(w)), (2, Value::Int(h)), (3, Value::Int(32)), (4, Value::Int(60))] {
                let n = var_name(a.get(i), e, t);
                e.set_var(t, &n, v);
            }
            Value::Bool(true)
        }
        "DeleteStack" => {
            let n = arg(e, t, a, 0).to_int().max(0) as usize;
            let len = e.stack.len();
            e.stack.truncate(len.saturating_sub(n));
            Value::Bool(true)
        }
        "DBCreateTable" => {
            let n = arg(e, t, a, 0).to_str().to_string();
            e.db.entry(n).or_default();
            Value::Bool(true)
        }
        "DBDeleteTable" => {
            let n = arg(e, t, a, 0).to_str().to_string();
            e.db.remove(&n);
            Value::Bool(true)
        }
        "DBGetTableCount" => Value::Int(e.db.len() as i64),
        "DBGetTable" => {
            let i = arg(e, t, a, 0).to_int().max(0) as usize;
            let mut names: Vec<String> = e.db.keys().cloned().collect();
            names.sort();
            match names.get(i) {
                Some(nm) => {
                    let n1 = var_name(a.get(1), e, t);
                    let n2 = var_name(a.get(2), e, t);
                    let nm = nm.clone();
                    e.set_var(t, &n1, Value::string(nm));
                    e.set_var(t, &n2, Value::Bool(true));
                    Value::Bool(true)
                }
                None => Value::Bool(false),
            }
        }
        "DBLoadTsvFile" => {
            let p = crate::pak::norm(&arg(e, t, a, 0).to_str());
            if let Some(d) = e.host.read(&p) {
                let s = String::from_utf8_lossy(&d).into_owned();
                let rows: Vec<Vec<String>> = s.lines().map(|l| l.split('\t').map(|x| x.to_string()).collect()).collect();
                e.db.insert(p, rows);
                Value::Bool(true)
            } else {
                Value::Bool(false)
            }
        }
        "Calc" => {
            let s = arg(e, t, a, 0).to_str().to_string();
            calc_string(e, t, &s)
        }
        other => {
            e.warn(format!("unsupported function {other}"));
            Value::str("")
        }
    }
}

fn list_compo(e: &Engine, ty: i64, parent: &str, rec: bool) -> Vec<String> {
    let pk = key(parent);
    let mut v: Vec<(u64, String)> = Vec::new();
    if !parent.is_empty() && e.cabinets.contains_key(&pk) {
        for n in &e.cabinets[&pk] {
            if let Some(c) = e.compos.get(n) {
                if ty == 0 || c.kind.type_id() == ty {
                    v.push((c.seq, c.name.clone()));
                }
            }
        }
    } else {
        for c in e.compos.map.values() {
            if ty != 0 && c.kind.type_id() != ty {
                continue;
            }
            if !parent.is_empty() {
                let mut p = c.parent();
                let mut ok = key(&p) == pk;
                let mut guard = 0;
                while !ok && rec && !p.is_empty() && guard < 32 {
                    p = e.compos.get(&p).map(|x| x.parent()).unwrap_or_default();
                    ok = key(&p) == pk;
                    guard += 1;
                }
                if !ok {
                    continue;
                }
            }
            v.push((c.seq, c.name.clone()));
        }
    }
    v.sort();
    let _ = CompoKind::Other;
    v.into_iter().map(|(_, n)| n).collect()
}

// ------------------------------------------------------------ Calc("...")

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(Value),
    Str(String),
    Id(String),
    Op(String),
}

fn lex(s: &str) -> Vec<Tok> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '"' {
            let mut s = String::new();
            i += 1;
            while i < c.len() {
                if c[i] == '"' {
                    if i + 1 < c.len() && c[i + 1] == '"' {
                        s.push('"');
                        i += 2;
                        continue;
                    }
                    break;
                }
                s.push(c[i]);
                i += 1;
            }
            i += 1;
            out.push(Tok::Str(s));
        } else if ch.is_ascii_digit() || (ch == '.' && i + 1 < c.len() && c[i + 1].is_ascii_digit()) {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            let t: String = c[st..i].iter().collect();
            out.push(Tok::Num(if t.contains('.') { Value::Float(t.parse().unwrap_or(0.0)) } else { Value::Int(t.parse().unwrap_or(0)) }));
        } else if ch.is_alphanumeric() || ch == '_' || ch == '@' || !ch.is_ascii() {
            let st = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '@' || !c[i].is_ascii()) {
                i += 1;
            }
            out.push(Tok::Id(c[st..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            if ["==", "!=", "<>", ">=", "<=", "++", "<<", ">>"].contains(&two.as_str()) {
                out.push(Tok::Op(two));
                i += 2;
            } else {
                out.push(Tok::Op(ch.to_string()));
                i += 1;
            }
        }
    }
    out
}

struct P<'a> {
    toks: Vec<Tok>,
    i: usize,
    e: &'a mut Engine,
    t: Option<usize>,
}

impl P<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }
    fn op(&mut self, o: &str) -> bool {
        if self.peek() == Some(&Tok::Op(o.to_string())) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> Value {
        self.or()
    }
    fn or(&mut self) -> Value {
        let mut l = self.and();
        loop {
            if self.op("|") {
                let r = self.and();
                l = binop(OpKind::Or, &l, &r);
            } else if self.op("^") {
                let r = self.and();
                l = binop(OpKind::Xor, &l, &r);
            } else {
                return l;
            }
        }
    }
    fn and(&mut self) -> Value {
        let mut l = self.cmp();
        while self.op("&") {
            let r = self.cmp();
            l = binop(OpKind::And, &l, &r);
        }
        l
    }
    fn cmp(&mut self) -> Value {
        let l = self.add();
        for (o, k) in [("==", OpKind::Equal), ("!=", OpKind::NEqual), ("<>", OpKind::NEqual), (">=", OpKind::EBig), ("<=", OpKind::ESmall), (">", OpKind::Big), ("<", OpKind::Small)] {
            if self.op(o) {
                let r = self.add();
                return binop(k, &l, &r);
            }
        }
        l
    }
    fn add(&mut self) -> Value {
        let mut l = self.mul();
        loop {
            if self.op("+") {
                let r = self.mul();
                l = binop(OpKind::Plus, &l, &r);
            } else if self.op("-") {
                let r = self.mul();
                l = binop(OpKind::Minus, &l, &r);
            } else if self.op("++") {
                let r = self.mul();
                l = binop(OpKind::ComboStr, &l, &r);
            } else {
                return l;
            }
        }
    }
    fn mul(&mut self) -> Value {
        let mut l = self.unary();
        loop {
            if self.op("*") {
                let r = self.unary();
                l = binop(OpKind::Mul, &l, &r);
            } else if self.op("/") {
                let r = self.unary();
                l = binop(OpKind::Div, &l, &r);
            } else if self.op("%") || self.peek() == Some(&Tok::Id("mod".into())) {
                if self.peek() == Some(&Tok::Id("mod".into())) {
                    self.i += 1;
                }
                let r = self.unary();
                l = binop(OpKind::Mod, &l, &r);
            } else {
                return l;
            }
        }
    }
    fn unary(&mut self) -> Value {
        if self.op("-") {
            let v = self.unary();
            return binop(OpKind::Minus, &Value::Int(0), &v);
        }
        if self.op("!") {
            let v = self.unary();
            return Value::Bool(!v.to_bool());
        }
        self.atom()
    }
    fn atom(&mut self) -> Value {
        match self.peek().cloned() {
            Some(Tok::Num(v)) => {
                self.i += 1;
                v
            }
            Some(Tok::Str(s)) => {
                self.i += 1;
                Value::string(s)
            }
            Some(Tok::Op(o)) if o == "(" => {
                self.i += 1;
                let v = self.expr();
                self.op(")");
                v
            }
            Some(Tok::Id(id)) => {
                self.i += 1;
                if self.op("(") {
                    let mut args = Vec::new();
                    if !self.op(")") {
                        loop {
                            // Pass simple variable names through so array functions work.
                            let start = self.i;
                            let v = self.expr();
                            let simple = self.i == start + 1 && matches!(self.toks.get(start), Some(Tok::Id(_)));
                            if simple {
                                if let Some(Tok::Id(n)) = self.toks.get(start) {
                                    args.push(Operand::Var(n.as_str().into()));
                                }
                            } else {
                                args.push(Operand::Lit(v));
                            }
                            if self.op(")") || self.peek().is_none() {
                                break;
                            }
                            self.op(",");
                        }
                    }
                    return call(self.e, self.t, &id, &args);
                }
                if self.op("[") {
                    let i = self.expr().to_int();
                    self.op("]");
                    return self.e.get_index(self.t, &id, i);
                }
                match id.as_str() {
                    "True" | "TRUE" | "true" => Value::Bool(true),
                    "False" | "FALSE" | "false" => Value::Bool(false),
                    _ => self.e.get_var(self.t, &id),
                }
            }
            _ => {
                self.i += 1;
                Value::str("")
            }
        }
    }
}

/// Evaluate a LiveMaker expression held in a string, e.g. "x = 1 + y".
pub fn calc_string(e: &mut Engine, t: Option<usize>, s: &str) -> Value {
    let toks = lex(s);
    // Assignment target?
    let mut target: Option<(String, Option<usize>)> = None;
    let mut start = 0;
    if let Some(Tok::Id(n)) = toks.first() {
        if toks.get(1) == Some(&Tok::Op("=".into())) {
            target = Some((n.clone(), None));
            start = 2;
        } else if toks.get(1) == Some(&Tok::Op("[".into())) {
            if let Some(close) = toks.iter().position(|x| *x == Tok::Op("]".into())) {
                if toks.get(close + 1) == Some(&Tok::Op("=".into())) {
                    target = Some((n.clone(), Some(close)));
                    start = close + 2;
                }
            }
        }
    }
    let idx = match &target {
        Some((_, Some(close))) => {
            let sub = toks[2..*close].to_vec();
            let mut p = P { toks: sub, i: 0, e, t };
            Some(p.expr().to_int())
        }
        _ => None,
    };
    let mut p = P { toks: toks[start..].to_vec(), i: 0, e, t };
    let v = p.expr();
    if let Some((n, _)) = target {
        match idx {
            Some(i) => e.set_index(t, &n, i, v.clone()),
            None => {
                if key(&n) == "@RESULT" {
                    if let Some(ti) = t {
                        e.threads[ti].frames.last_mut().unwrap().result.set(v.clone());
                    }
                } else {
                    e.set_var(t, &n, v.clone());
                }
            }
        }
    }
    let _ = (split_names, Var::new(VType::Any, Value::Int(0)));
    v
}
