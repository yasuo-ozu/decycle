//! Tokens printed the way Rust code is written, for messages: `crate::m::Tr<Vec<A>>`, not the
//! `crate :: m :: Tr < Vec < A > >` that `to_token_stream().to_string()` gives.
//!
//! It spaces tokens the way rustfmt does for the types, paths, bounds and headers that messages
//! show. It is for reading only: nothing parses it back, and an unusual token sequence may come out
//! spaced oddly, never with tokens changed.

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use template_quote::ToTokens;

/// `tokens`, spaced as written: `impl<S, A> Parse<A> for Expr<S>`, `&'a [Box<T>; 2]`,
/// `<X as Tr>::Y: Tr<Out = u8>`, `for<'r> Sub<'r>: Tr`.
pub(crate) fn written(tokens: &impl ToTokens) -> String {
    let mut out = String::new();
    write_stream(tokens.to_token_stream(), &mut out);
    out
}

/// What the previous token was, as far as spacing cares.
#[derive(Clone, Copy, PartialEq)]
enum Prev {
    /// Nothing yet: the start of the text or of a group.
    Start,
    /// A keyword that a following `(`, `<` or `::` is spaced from (`impl`, `dyn`, `where`, ..).
    Keyword,
    /// `impl`, `for` and `fn`: no space before their `<` or `(` (`impl<T>`, `for<'r>`, `fn(u8)`).
    Opener,
    /// Any other ident, or a literal.
    Word,
    /// A punctuation char that joins the next token (`:` of `::`, `-` of `->`, `'` of `'a`).
    Joint,
    /// The end of `::`.
    PathSep,
    /// A char after which nothing is spaced: `<`, `&`, `*`, `!`, `?`.
    Tight,
    /// `>`.
    Close,
    /// A char that is followed by a space: `,`, `;`, `:`, `=`, `+`, `->`.
    Spaced,
    /// A group.
    Group,
}

const KEYWORDS: &[&str] = &[
    "as", "async", "const", "dyn", "else", "enum", "extern", "if", "in", "let", "match", "mod",
    "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "type", "union", "unsafe",
    "use", "where", "while",
];
const OPENERS: &[&str] = &["impl", "for", "fn"];

fn write_stream(stream: TokenStream, out: &mut String) {
    let mut prev = Prev::Start;
    // The char of the previous token, when it was a punctuation char joined to this one.
    let mut joined = None;
    for tt in stream {
        prev = write_tree(tt, prev, &mut joined, out);
    }
}

fn write_tree(tt: TokenTree, prev: Prev, joined: &mut Option<char>, out: &mut String) -> Prev {
    let joined_to = joined.take();
    let tight_after = |prev| {
        matches!(
            prev,
            Prev::Start | Prev::Joint | Prev::PathSep | Prev::Tight
        )
    };
    match tt {
        TokenTree::Ident(ident) => {
            let word = ident.to_string();
            space_unless(out, tight_after(prev));
            out.push_str(&word);
            if OPENERS.contains(&word.as_str()) {
                Prev::Opener
            } else if KEYWORDS.contains(&word.as_str()) {
                Prev::Keyword
            } else {
                Prev::Word
            }
        }
        TokenTree::Literal(lit) => {
            space_unless(out, tight_after(prev));
            out.push_str(&lit.to_string());
            Prev::Word
        }
        TokenTree::Group(group) => {
            let (open, close) = match group.delimiter() {
                Delimiter::Parenthesis => ("(", ")"),
                Delimiter::Bracket => ("[", "]"),
                Delimiter::Brace => ("{ ", " }"),
                Delimiter::None => ("", ""),
            };
            let tight_before = match group.delimiter() {
                Delimiter::Parenthesis => matches!(prev, Prev::Opener | Prev::Word),
                _ => false,
            };
            space_unless(out, tight_before || tight_after(prev));
            out.push_str(open);
            write_stream(group.stream(), out);
            out.push_str(close);
            Prev::Group
        }
        TokenTree::Punct(punct) => {
            let ch = punct.as_char();
            let joint = punct.spacing() == Spacing::Joint;
            match joined_to {
                // The second `:` of `::`.
                Some(':') if ch == ':' => {
                    out.push(':');
                    return Prev::PathSep;
                }
                // `->` and `=>`, spaced on both sides.
                Some('-' | '=') if ch == '>' => {
                    out.push('>');
                    return Prev::Spaced;
                }
                _ => {}
            }
            if joint {
                *joined = Some(ch);
            }
            let tight_before = match ch {
                ',' | ';' | '>' => true,
                // `Stmt: Tr`, but `for ::std::X` and `, ::x`.
                ':' if !joint => true,
                ':' => !matches!(prev, Prev::Keyword | Prev::Opener | Prev::Spaced),
                '<' => matches!(prev, Prev::Word | Prev::Opener | Prev::PathSep),
                '!' => prev == Prev::Word,
                _ => false,
            };
            space_unless(out, tight_before || tight_after(prev));
            out.push(ch);
            if joint {
                Prev::Joint
            } else {
                match ch {
                    '<' | '&' | '*' | '!' | '?' | '\'' | '#' => Prev::Tight,
                    '>' => Prev::Close,
                    _ => Prev::Spaced,
                }
            }
        }
    }
}

fn space_unless(out: &mut String, tight: bool) {
    if !tight && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::written;
    use syn::parse_quote;

    #[test]
    fn paths_types_and_headers_come_out_as_written() {
        let cases: Vec<(proc_macro2::TokenStream, &str)> = vec![
            (parse_quote!(crate::outer::Named), "crate::outer::Named"),
            (parse_quote!(::syan::Parse<u8>), "::syan::Parse<u8>"),
            (parse_quote!(Vec<Box<Stmt<S>>>), "Vec<Box<Stmt<S>>>"),
            (
                parse_quote!(impl<S, A: Copy> Parse<A> for Expr<S>),
                "impl<S, A: Copy> Parse<A> for Expr<S>",
            ),
            (
                parse_quote!(impl ::syan::Parse<A> for ::std::boxed::Box<T>),
                "impl ::syan::Parse<A> for ::std::boxed::Box<T>",
            ),
            (parse_quote!([Box<Value<S>>; 2]), "[Box<Value<S>>; 2]"),
            (parse_quote!((Stmt<S>, Leaf)), "(Stmt<S>, Leaf)"),
            (parse_quote!(&'a mut [T]), "&'a mut [T]"),
            (
                parse_quote!(<Wrap<Stmt> as Proj>::Y: Tr),
                "<Wrap<Stmt> as Proj>::Y: Tr",
            ),
            (
                parse_quote!(for<'r> Sub<'r>: Tr<&'r u8>),
                "for<'r> Sub<'r>: Tr<&'r u8>",
            ),
            (
                parse_quote!(Tr<A, Out = u8> + Send + ?Sized),
                "Tr<A, Out = u8> + Send + ?Sized",
            ),
            (parse_quote!(dyn Fn(&Self) -> u8), "dyn Fn(&Self) -> u8"),
            (parse_quote!(fn(u8) -> *const T), "fn(u8) -> *const T"),
            (parse_quote!(A<{ N + 1 }>), "A<{ N + 1 }>"),
            (parse_quote!(impl !Tr for A), "impl !Tr for A"),
            (
                parse_quote!(
                    #[decycle]
                    use crate::outer::Named;
                ),
                "#[decycle] use crate::outer::Named;",
            ),
        ];
        for (tokens, expected) in cases {
            assert_eq!(written(&tokens), expected);
        }
    }
}
