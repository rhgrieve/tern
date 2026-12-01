//! Code in messages in colour. What each piece of code is, is read with the message, off the main
//! thread; its colour is chosen when it is shown, from the light or dark style it is shown in.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// What a piece of code is, as far as its colour goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ink {
    Comment,
    Keyword,
    String,
    /// Numbers, and words the language gives a value: `true`, `None`.
    Constant,
    Type,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// In bytes of the code.
    pub range: Range<usize>,
    pub ink: Ink,
}

/// Longer code is shown as it is: colour would cost more than it gives.
const MAX_BYTES: usize = 32 << 10;
/// A line this long is likely data, which some languages' rules take long over. A rule that
/// would take too long on any line fails, and the code is shown without colour.
const MAX_LINE: usize = 2000;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Names Teams and others give languages, where they are not the name of one or of its files.
const ALSO: [(&str, &str); 14] = [
    ("csharp", "cs"),
    ("c#", "cs"),
    ("cplusplus", "cpp"),
    ("golang", "go"),
    ("shell", "sh"),
    ("console", "sh"),
    ("zsh", "sh"),
    ("powershell", "ps1"),
    ("objectivec", "m"),
    ("objective-c", "m"),
    ("objc", "m"),
    ("dockerfile", "Dockerfile"),
    ("jsonc", "json"),
    ("visual basic", "vb"),
];

/// Said to be no language at all.
const PLAIN: [&str; 4] = ["text", "plain", "plaintext", "none"];

fn syntax(language: Option<&str>, code: &str) -> Option<&'static SyntaxReference> {
    let syntaxes = &*SYNTAXES;
    match language
        .map(str::trim)
        .filter(|language| !language.is_empty())
    {
        Some(language) => {
            let lower = language.to_ascii_lowercase();
            if PLAIN.contains(&lower.as_str()) {
                return None;
            }
            let token = ALSO
                .iter()
                .find(|(name, _)| *name == lower)
                .map_or(language, |(_, token)| token);
            syntaxes.find_syntax_by_token(token)
        }
        // Only what the code says of itself: `#!/bin/sh`, `<?xml`.
        None => syntaxes.find_syntax_by_first_line(code.lines().next()?),
    }
}

/// What each scope a language's rules name is drawn as.
fn ink_of(scope: Scope) -> Option<Ink> {
    let name = scope.build_string();
    let is = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    if is("comment") {
        Some(Ink::Comment)
    } else if is("string") {
        Some(Ink::String)
    } else if is("constant.numeric") || is("constant.language") || is("constant.character") {
        Some(Ink::Constant)
    } else if is("keyword") || is("storage") || is("entity.name.tag") {
        Some(Ink::Keyword)
    } else if is("entity.name.type")
        || is("entity.name.class")
        || is("entity.name.struct")
        || is("entity.name.enum")
        || is("entity.other.inherited-class")
        || is("support.type")
        || is("support.class")
        || is("entity.other.attribute-name")
    {
        Some(Ink::Type)
    } else if is("entity.name.function")
        || is("support.function")
        || is("variable.function")
        || is("support.macro")
        || is("entity.name.macro")
    {
        Some(Ink::Function)
    } else {
        None
    }
}

/// What the pieces of `code` are; none when it is not known which language it is in.
pub fn tokens(language: Option<&str>, code: &str) -> Arc<[Token]> {
    if code.len() > MAX_BYTES || code.lines().any(|line| line.len() > MAX_LINE) {
        return Arc::new([]);
    }
    let key = {
        let mut hasher = std::hash::DefaultHasher::new();
        (language, code).hash(&mut hasher);
        hasher.finish()
    };
    static KNOWN: LazyLock<Mutex<HashMap<u64, Arc<[Token]>>>> = LazyLock::new(Default::default);
    if let Some(known) = KNOWN.lock().ok().and_then(|known| known.get(&key).cloned()) {
        return known;
    }
    let tokens: Arc<[Token]> = syntax(language, code)
        .and_then(|syntax| read(syntax, code))
        .unwrap_or_default()
        .into();
    if let Ok(mut known) = KNOWN.lock() {
        // Messages are read again and again; their code need not be.
        if known.len() >= 512 {
            known.clear();
        }
        known.insert(key, tokens.clone());
    }
    tokens
}

fn read(syntax: &SyntaxReference, code: &str) -> Option<Vec<Token>> {
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut inks: HashMap<Scope, Option<Ink>> = HashMap::new();
    let mut tokens: Vec<Token> = Vec::new();
    let mut line_start = 0;
    for line in LinesWithEndings::from(code) {
        let changes = state.parse_line(line, &SYNTAXES).ok()?;
        let mut from = 0;
        let mut add = |stack: &ScopeStack, to: usize| {
            // The innermost scope that has a colour gives it.
            let ink = stack
                .as_slice()
                .iter()
                .rev()
                .find_map(|scope| *inks.entry(*scope).or_insert_with(|| ink_of(*scope)));
            let range = line_start + from..line_start + to;
            if let Some(ink) = ink.filter(|_| !range.is_empty()) {
                match tokens.last_mut() {
                    Some(last) if last.ink == ink && last.range.end == range.start => {
                        last.range.end = range.end;
                    }
                    _ => tokens.push(Token { range, ink }),
                }
            }
            from = to;
        };
        for (at, change) in changes {
            add(&stack, at);
            stack.apply(&change).ok()?;
        }
        add(&stack, line.len());
        line_start += line.len();
    }
    Some(tokens)
}

/// The colour of each ink, for light and dark styles: GNOME's palette, dark enough to read on
/// light and light enough to read on dark.
fn colour(ink: Ink, dark: bool) -> Option<(u16, u16, u16)> {
    let hex = match (ink, dark) {
        (Ink::Comment, _) => return None,
        (Ink::Keyword, false) => 0x1a5fb4,
        (Ink::Keyword, true) => 0x99c1f1,
        (Ink::String, false) => 0x26794a,
        (Ink::String, true) => 0x8ff0a4,
        (Ink::Constant, false) => 0xc64600,
        (Ink::Constant, true) => 0xffbe6f,
        (Ink::Type, false) => 0xa51d2d,
        (Ink::Type, true) => 0xf99491,
        (Ink::Function, false) => 0x813d9c,
        (Ink::Function, true) => 0xdc8add,
    };
    // Pango's channels are 16 bits.
    let channel = |shift: u32| ((hex >> shift) & 0xff) as u16 * 0x101;
    Some((channel(16), channel(8), channel(0)))
}

/// Comments are written in the colour of the text, fainter.
const COMMENT_ALPHA: u16 = 0xa8 * 0x101;

pub fn attributes(tokens: &[Token], dark: bool) -> gtk4::pango::AttrList {
    use gtk4::pango;
    let list = pango::AttrList::new();
    for token in tokens {
        let (Ok(start), Ok(end)) = (
            u32::try_from(token.range.start),
            u32::try_from(token.range.end),
        ) else {
            continue;
        };
        let add = |mut attribute: pango::Attribute| {
            attribute.set_start_index(start);
            attribute.set_end_index(end);
            list.insert(attribute);
        };
        match colour(token.ink, dark) {
            Some((red, green, blue)) => {
                add(pango::AttrColor::new_foreground(red, green, blue).into())
            }
            None => {
                add(pango::AttrInt::new_foreground_alpha(COMMENT_ALPHA).into());
                add(pango::AttrInt::new_style(pango::Style::Italic).into());
            }
        }
    }
    list
}

type Shown = Vec<(gtk4::glib::WeakRef<gtk4::Label>, Arc<[Token]>)>;

thread_local! {
    /// The code shown, to colour again when the style changes.
    static SHOWN: RefCell<Shown> = const { RefCell::new(Vec::new()) };
    static FOLLOWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Colours the code `label` shows, now and whenever the style changes from light to dark.
pub fn paint(label: &gtk4::Label, tokens: Arc<[Token]>) {
    use gtk4::prelude::*;
    use libadwaita as adw;
    let style = adw::StyleManager::default();
    label.set_attributes(Some(&attributes(&tokens, style.is_dark())));
    if !FOLLOWS.replace(true) {
        style.connect_dark_notify(|style| {
            let dark = style.is_dark();
            SHOWN.with_borrow(|shown| {
                for (label, tokens) in shown {
                    if let Some(label) = label.upgrade() {
                        label.set_attributes(Some(&attributes(tokens, dark)));
                    }
                }
            });
        });
    }
    SHOWN.with_borrow_mut(|shown| {
        // Rows are used again for other messages, and go.
        shown.retain(|(known, _)| known.upgrade().is_some_and(|known| &known != label));
        if !tokens.is_empty() {
            shown.push((label.downgrade(), tokens));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each piece of `code` with a colour, as `ink:text`.
    fn inked(language: Option<&str>, code: &str) -> Vec<String> {
        tokens(language, code)
            .iter()
            .map(|token| format!("{:?}:{}", token.ink, &code[token.range.clone()]))
            .collect()
    }

    #[test]
    fn code_is_read_in_its_language() {
        let found = inked(
            Some("rust"),
            "// one\nfn main() { let x: u32 = 1; println!(\"hi\"); }\n",
        );
        for wanted in [
            "Comment:// one\n",
            "Keyword:fn",
            "Function:main",
            "Constant:1",
            "String:\"hi\"",
            "Function:println!",
        ] {
            assert!(found.iter().any(|it| it == wanted), "{wanted} in {found:?}");
        }
        // As Teams names them, and by their files.
        for (language, code, wanted) in [
            ("Python", "def f():\n    return None\n", "Constant:None"),
            ("C#", "class A { }", "Keyword:class"),
            ("csharp", "class A { }", "Keyword:class"),
            ("TypeScript", "let a: number = 1;", "Constant:1"),
            ("ts", "let a: number = 1;", "Constant:1"),
            ("PowerShell", "$a = 1 # one", "Comment:# one"),
            ("JSON", "{\"a\": true}", "Constant:true"),
            ("toml", "a = \"b\"", "String:\"b\""),
        ] {
            let found = inked(Some(language), code);
            assert!(found.iter().any(|it| it == wanted), "{language}: {found:?}");
        }
    }

    #[test]
    fn code_says_what_it_is_or_stays_plain() {
        assert!(inked(None, "#!/bin/sh\necho \"hi\"\n").contains(&"String:\"hi\"".into()));
        assert!(inked(None, "let x = 1;").is_empty());
        assert!(inked(Some("text"), "let x = 1;").is_empty());
        assert!(inked(Some("no such language"), "let x = 1;").is_empty());
    }

    #[test]
    fn pieces_never_cut_a_letter_and_long_code_stays_plain() {
        let code = "let é = \"ünï\"; // çödé 日本\n";
        for token in tokens(Some("rust"), code).iter() {
            assert!(code.is_char_boundary(token.range.start));
            assert!(code.is_char_boundary(token.range.end));
        }
        let long = "let x = 1;\n".repeat(MAX_BYTES / 10);
        assert!(tokens(Some("rust"), &long).is_empty());
        let wide = format!("let x = \"{}\";", "a".repeat(MAX_LINE));
        assert!(tokens(Some("rust"), &wide).is_empty());
    }

    #[test]
    fn colours_are_readable_in_both_styles() {
        // Contrast against a white and a dark background, by WCAG's measure.
        let light = |(red, green, blue): (u16, u16, u16)| {
            let channel = |value: u16| {
                let value = f64::from(value) / 65535.0;
                if value <= 0.03928 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
        };
        let contrast = |a: f64, b: f64| (a.max(b) + 0.05) / (a.min(b) + 0.05);
        let dark_background = light((0x24 * 0x101, 0x24 * 0x101, 0x24 * 0x101));
        for ink in [
            Ink::Keyword,
            Ink::String,
            Ink::Constant,
            Ink::Type,
            Ink::Function,
        ] {
            let on_light = contrast(light(colour(ink, false).unwrap()), 1.0);
            let on_dark = contrast(light(colour(ink, true).unwrap()), dark_background);
            assert!(on_light >= 4.5, "{ink:?} on light: {on_light}");
            assert!(on_dark >= 4.5, "{ink:?} on dark: {on_dark}");
        }
    }
}
