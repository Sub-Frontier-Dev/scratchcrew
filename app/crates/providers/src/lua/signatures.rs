//! The standard library of Lua. It is written in C, so its signatures come from the Lua language
//! server, which has Lua files with the functions and their types. They are templates for all
//! versions of Lua: lines such as `---#if VERSION >= 5.4 then` choose what a version has.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::files;
use super::project::Runtime;
use crate::downloads::{Cache, Shelf};
use crate::registry::{self, Address, Checksum};

const RELEASE: &str = "3.19.4";
/// The archive for one system. The templates are the same in each one.
const ARCHIVE: &str = "lua-language-server-3.19.4-linux-x64.tar.gz";
const SHA256: &str = "a43117ea088ff99c5b312e57c2d491d5fe4d31c9014550778d95aee1e356a558";
const SITE: &str = "https://github.com/LuaLS/lua-language-server/releases/download";

/// What the call `fetch` needs to write the signatures.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    templates: PathBuf,
    runtime: Runtime,
}

pub(super) fn unpacked(cache: &Cache) -> PathBuf {
    Shelf::named(cache, "luals", SITE).file(RELEASE)
}

/// The key for the signatures of a version of Lua. None if the templates are not in the cache.
pub(super) fn key(cache: &Cache, runtime: &Runtime) -> Option<Key> {
    let templates = unpacked(cache).join("meta/template");
    templates.is_dir().then(|| Key { templates, runtime: runtime.clone() })
}

/// Gets the templates into the cache.
pub(super) fn download(cache: &Cache) -> Result<()> {
    let folder = unpacked(cache);
    let archive = folder.with_file_name(ARCHIVE);
    let url = Address::new(SITE).at(format!("{RELEASE}/{ARCHIVE}"));
    if !registry::download(&url, &archive, Some(&Checksum::Sha256(SHA256.into())))? {
        bail!("there is no {url}");
    }
    registry::unpack(&archive, &folder, 0, registry::LARGEST_SOURCE).map(drop)
}

/// Writes one file for each library of the version, such as `string.lua`.
pub(super) fn write(key: &Key, target: &Path) -> Result<()> {
    for template in files::entries(&key.templates, |name| name.ends_with(".lua")) {
        let text = compile(&files::text(&template)?, &key.runtime).with_context(|| format!("cannot read {}", template.display()))?;
        if let Some(text) = text {
            let file = target.join(files::name(&template));
            std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
        }
    }
    Ok(())
}

/// One `---#if`: whether the current branch counts, and whether an earlier branch did.
struct Choice {
    is_on: bool,
    was_on: bool,
}

/// The template for one version of Lua. None if this version does not have the library.
fn compile(template: &str, runtime: &Runtime) -> Result<Option<String>> {
    let (mut out, mut choices): (String, Vec<Choice>) = (String::new(), Vec::new());
    // The comment above a declaration, and whether it names other versions than this one.
    let (mut comment, mut is_other) = (String::new(), false);
    for line in template.lines() {
        // The rest of the line stands for a text of another file, which describes the name.
        let (code, mark) = line.split_once("---#").map_or((line, None), |(code, mark)| (code, Some(mark.trim())));
        if let Some(mark) = mark
            && let Some(library) = choose(mark, runtime, &mut choices)?
        {
            if library == Library::Absent {
                return Ok(None);
            }
            continue;
        }
        if mark.is_some() && code.trim().is_empty() || choices.iter().any(|c| !c.is_on) {
            continue;
        }
        if let Some(versions) = code.trim().strip_prefix("---@version") {
            is_other |= !holds(versions, runtime)?;
        }
        comment += code.trim_end_matches([' ', '#']);
        comment.push('\n');
        if !code.trim_start().starts_with("---") {
            let whole = std::mem::take(&mut comment);
            if !std::mem::take(&mut is_other) {
                out += &whole;
            }
        }
    }
    if !choices.is_empty() {
        bail!("an `---#if` has no end");
    }
    Ok(Some(out + &comment).filter(|text| !text.trim().is_empty()))
}

#[derive(PartialEq)]
enum Library {
    Present,
    Absent,
}

/// Follows a mark that chooses between versions. None for another mark.
fn choose(mark: &str, runtime: &Runtime, choices: &mut Vec<Choice>) -> Result<Option<Library>> {
    if let Some(condition) = mark.strip_prefix("if ").and_then(|m| m.strip_suffix("then DISABLE() end")) {
        return Ok(Some(if is_true(condition, runtime)? { Library::Absent } else { Library::Present }));
    }
    if let Some(condition) = mark.strip_prefix("if ").and_then(|m| m.strip_suffix("then")) {
        let is_on = is_true(condition, runtime)?;
        choices.push(Choice { is_on, was_on: is_on });
    } else if let Some(condition) = mark.strip_prefix("elseif ").and_then(|m| m.strip_suffix("then")) {
        let choice = choices.last_mut().context("an `---#elseif` without an `---#if`")?;
        choice.is_on = !choice.was_on && is_true(condition, runtime)?;
        choice.was_on |= choice.is_on;
    } else if mark == "else" {
        let choice = choices.last_mut().context("an `---#else` without an `---#if`")?;
        choice.is_on = !choice.was_on;
    } else if mark == "end" {
        choices.pop().context("an `---#end` without an `---#if`")?;
    } else if mark.starts_with("DES") {
        return Ok(None);
    } else {
        bail!("the mark `---#{mark}` is not known");
    }
    Ok(Some(Library::Present))
}

/// A condition such as `VERSION <= 5.1 and not JIT`.
fn is_true(condition: &str, runtime: &Runtime) -> Result<bool> {
    let term = |term: &str| -> Result<bool> {
        let (term, wanted) = term.trim().strip_prefix("not ").map_or((term.trim(), true), |rest| (rest.trim(), false));
        if term == "JIT" {
            return Ok(runtime.jit == wanted);
        }
        let comparison = term.strip_prefix("VERSION").with_context(|| format!("the condition `{term}` is not known"))?;
        Ok(compares(comparison.trim(), runtime)? == wanted)
    };
    let all = |terms: &str| terms.split(" and ").try_fold(true, |so_far, one| Ok::<_, anyhow::Error>(so_far & term(one)?));
    condition.split(" or ").try_fold(false, |so_far, terms| Ok(so_far | all(terms)?))
}

/// True if the version of Lua is as an operator and a number say, such as `>= 5.4`. `== JIT` means LuaJIT.
fn compares(comparison: &str, runtime: &Runtime) -> Result<bool> {
    let end = comparison.find(|c: char| !"<>=~".contains(c)).unwrap_or(comparison.len());
    let (operator, version) = comparison.split_at(end);
    if (operator, version.trim()) == ("==", "JIT") {
        return Ok(runtime.jit);
    }
    let order = number(&runtime.lua)?.cmp(&number(version.trim())?);
    Ok(match operator {
        "==" => order.is_eq(),
        "~=" => order.is_ne(),
        "<" => order.is_lt(),
        "<=" => order.is_le(),
        ">" => order.is_gt(),
        ">=" => order.is_ge(),
        _ => bail!("the comparison `{comparison}` is not known"),
    })
}

/// True if a list of versions such as `<5.2, >5.5` or `5.1, JIT` holds this one. The numbers belong to it.
fn holds(versions: &str, runtime: &Runtime) -> Result<bool> {
    let one = |version: &str| match version.trim() {
        "JIT" => Ok(runtime.jit),
        version => {
            let operator = if version.starts_with('<') {
                "<="
            } else if version.starts_with('>') {
                ">="
            } else {
                "=="
            };
            compares(&format!("{operator} {}", version.trim_start_matches(['<', '>'])), runtime)
        }
    };
    versions.split(',').try_fold(false, |so_far, version| Ok(so_far | one(version)?))
}

fn number(version: &str) -> Result<(u32, u32)> {
    let (major, minor) = version.split_once('.').with_context(|| format!("`{version}` is no version of Lua"))?;
    Ok((major.parse().with_context(|| format!("`{version}` is no version of Lua"))?, minor.parse().with_context(|| format!("`{version}` is no version of Lua"))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "---@meta string

---#DES 'string'
string = {}

---#DES 'string.dump'
---#if VERSION >= 5.3 or JIT then
---@param strip? boolean
function string.dump(f, strip) end
---#else
function string.dump(f) end
---#end

---@version <5.1, JIT
---@param x number
function string.old(x) end

---@version >5.4
---@alias mode
---| \"n\" # ---#DESTAIL 'mode.n'
function string.new(mode) end

---#if VERSION <= 5.1 and not JIT then
A = 1
---#elseif VERSION == 5.2 then
A = 2
---#else
---#if VERSION == JIT then
A = \"jit\"
---#end
A = 3
---#end
function string.last() end
";

    fn declared(template: &str, lua: &str, jit: bool) -> Option<Vec<String>> {
        let text = compile(template, &Runtime { lua: lua.into(), jit }).unwrap()?;
        Some(text.lines().filter(|l| !l.starts_with("---") && !l.is_empty()).map(String::from).collect())
    }

    #[test]
    fn a_template_gives_what_each_version_of_lua_has() {
        let (old, new, last) = ("function string.old(x) end", "function string.new(mode) end", "function string.last() end");
        let (short, long) = ("function string.dump(f) end", "function string.dump(f, strip) end");
        for (lua, jit, expected) in [
            ("5.1", false, vec!["string = {}", short, old, "A = 1", last]),
            ("5.1", true, vec!["string = {}", long, old, "A = \"jit\"", "A = 3", last]),
            ("5.2", false, vec!["string = {}", short, "A = 2", last]),
            ("5.3", false, vec!["string = {}", long, "A = 3", last]),
            ("5.5", false, vec!["string = {}", long, new, "A = 3", last]),
        ] {
            assert_eq!(declared(TEMPLATE, lua, jit).unwrap(), expected, "{lua} {jit}");
        }
        let text = compile(TEMPLATE, &Runtime { lua: "5.4".into(), jit: false }).unwrap().unwrap();
        assert!(text.contains("---@param strip? boolean\nfunction string.dump(f, strip) end") && text.contains("---| \"n\"\nfunction"), "{text}");
        assert!(!text.contains("---#") && !text.contains("DES") && !text.contains("---@param x number"), "{text}");
    }

    #[test]
    fn a_library_of_another_version_is_left_out() {
        let bit32 = "---#if VERSION ~= 5.2 then DISABLE() end\nbit32 = {}\n";
        assert_eq!(declared(bit32, "5.2", false), Some(vec!["bit32 = {}".into()]));
        assert_eq!(declared(bit32, "5.4", false), None);
        assert_eq!(declared("---#if not JIT then DISABLE() end\nffi = {}\n", "5.1", false), None);
    }

    #[test]
    fn a_mark_that_is_not_known_is_an_error() {
        for template in ["---#while x", "---#if VERSION is 5.1 then\n---#end", "---#if WINDOWS then\n---#end", "---#if JIT then", "---#end", "---@version new\nx = 1"] {
            assert!(compile(template, &Runtime { lua: "5.4".into(), jit: false }).is_err(), "{template}");
        }
    }
}
