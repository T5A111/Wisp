/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Wisp: what a page copies has other forms besides the plain text, such as HTML. The messages
//! to and from the embedder have room for one string, so the forms follow the text in it. The
//! embedder keeps them, because the next page may be in another process.

const MARK: &str = "\0\u{1}forms\0";

/// The type and the content of each other form.
pub type Forms = Vec<(String, String)>;

pub fn join(plain: &str, forms: &[(String, String)]) -> String {
    // A page cannot make a text that looks like one with forms.
    let mut text = plain.replace(MARK, "");
    if !forms.is_empty() {
        text.push_str(MARK);
        let parts: Vec<_> = forms
            .iter()
            .flat_map(|(kind, content)| [kind.replace('\0', ""), content.replace('\0', "")])
            .collect();
        text.push_str(&parts.join("\0"));
    }
    text
}

pub fn split(text: &str) -> (&str, Forms) {
    let Some((plain, rest)) = text.split_once(MARK) else {
        return (text, vec![]);
    };
    let parts: Vec<_> = rest.split('\0').collect();
    let forms = parts
        .chunks_exact(2)
        .map(|pair| (pair[0].to_owned(), pair[1].to_owned()));
    (plain, forms.collect())
}
