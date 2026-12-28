//! Procedural macros that give back what they get, so that only the places of the tokens matter.
use proc_macro::{Delimiter, Group, TokenStream, TokenTree};

/// The item as it is.
#[proc_macro_attribute]
pub fn same(_: TokenStream, item: TokenStream) -> TokenStream {
    item
}

/// The item, where `here!()` is replaced with the arguments.
#[proc_macro_attribute]
pub fn put(args: TokenStream, item: TokenStream) -> TokenStream {
    fn go(s: TokenStream, args: &TokenStream) -> TokenStream {
        let all: Vec<TokenTree> = s.into_iter().collect();
        let mut out = vec![];
        let mut k = 0;
        while k < all.len() {
            match &all[k] {
                TokenTree::Ident(i) if i.to_string() == "here" => {
                    out.push(TokenTree::Group(Group::new(
                        Delimiter::Parenthesis,
                        args.clone(),
                    )));
                    k += 2;
                }
                TokenTree::Group(g) => {
                    let mut new = Group::new(g.delimiter(), go(g.stream(), args));
                    new.set_span(g.span());
                    out.push(TokenTree::Group(new));
                }
                t => out.push(t.clone()),
            }
            k += 1;
        }
        out.into_iter().collect()
    }
    go(item, &args)
}

/// Its arguments as they are.
#[proc_macro]
pub fn just(all: TokenStream) -> TokenStream {
    all
}

/// How the arguments are grouped, as a text: `<..>` is a group without brackets.
#[proc_macro]
pub fn groups(all: TokenStream) -> TokenStream {
    fn go(s: TokenStream, out: &mut String) {
        for t in s {
            match t {
                TokenTree::Group(g) => {
                    let (open, close) = match g.delimiter() {
                        Delimiter::Parenthesis => ('(', ')'),
                        Delimiter::Brace => ('{', '}'),
                        Delimiter::Bracket => ('[', ']'),
                        Delimiter::None => ('<', '>'),
                    };
                    out.push(open);
                    go(g.stream(), out);
                    out.push(close);
                }
                t => out.push_str(&t.to_string()),
            }
            out.push(' ');
        }
    }
    let mut out = String::new();
    go(all, &mut out);
    TokenTree::Literal(proc_macro::Literal::string(&out)).into()
}

/// Takes the place of the usual `derive`, as `macro_rules_attribute::derive` does.
#[proc_macro_attribute]
pub fn derive(args: TokenStream, item: TokenStream) -> TokenStream {
    let name = item
        .clone()
        .into_iter()
        .skip_while(|t| t.to_string() != "struct")
        .nth(1)
        .unwrap();
    let mut out: TokenStream = format!("#[::core::prelude::v1::derive({args})]")
        .parse()
        .unwrap();
    out.extend(item);
    out.extend(
        format!(
            "impl {name} {{ pub const DERIVED: &'static str = {:?}; }}",
            args.to_string()
        )
        .parse::<TokenStream>()
        .unwrap(),
    );
    out
}

fn literal(s: &str) -> TokenStream {
    TokenTree::Literal(proc_macro::Literal::string(s)).into()
}
/// The text of what it gets.
#[proc_macro]
pub fn text(all: TokenStream) -> TokenStream {
    literal(&all.to_string())
}
/// The same after each token was taken out and put back.
#[proc_macro]
pub fn text_again(all: TokenStream) -> TokenStream {
    fn again(s: TokenStream) -> TokenStream {
        let one = |t| match t {
            TokenTree::Group(g) => {
                TokenTree::Group(proc_macro::Group::new(g.delimiter(), again(g.stream())))
            }
            t => t,
        };
        s.into_iter().map(one).collect()
    }
    literal(&again(all).to_string())
}
/// The text of each token.
#[proc_macro]
pub fn texts(all: TokenStream) -> TokenStream {
    literal(
        &all.into_iter()
            .map(|t| t.to_string())
            .collect::<Vec<_>>()
            .join("|"),
    )
}
/// Read from a string, and put together with something else.
#[proc_macro]
pub fn text_of_text(all: TokenStream) -> TokenStream {
    let s = all.into_iter().next().unwrap().to_string();
    let mut t: TokenStream = s.trim_matches('"').parse().unwrap();
    t.extend("+ x::<u8>(1)".parse::<TokenStream>().unwrap());
    literal(&t.to_string())
}
