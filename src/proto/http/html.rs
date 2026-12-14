// Ported from mautrix-meta's messagix (pkg/messagix/httpclient/js_module_parser.go `findTags`,
// which uses golang.org/x/net/html's tokenizer), AGPL-3.0-or-later.
//
// A small tokenizer that only extracts `<script>` (attributes + raw content) and `<link>` tags,
// skipping comments and the content of other raw-text elements like the Go tokenizer does.

use std::collections::HashMap;

pub(crate) type AttributeMap = HashMap<String, String>;

#[derive(Debug, Clone, Default)]
pub(crate) struct ScriptTag {
    pub attributes: AttributeMap,
    pub content: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LinkTag {
    pub attributes: AttributeMap,
}

/// Elements whose content is raw text for the Go tokenizer (x/net/html `readStartTag`).
const RAW_TEXT_TAGS: &[&str] = &[
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
];

/// MX `findTags`: all script tags (content with `,BootloaderConfig` replaced by `,`) and link
/// tags, in document order.
pub(crate) fn find_tags(html: &str) -> (Vec<ScriptTag>, Vec<LinkTag>) {
    let b = html.as_bytes();
    let len = b.len();
    let mut scripts = Vec::new();
    let mut links = Vec::new();
    let mut i = 0;
    while i < len {
        let Some(off) = b[i..].iter().position(|&c| c == b'<') else {
            break;
        };
        let p = i + off;
        let next = b.get(p + 1).copied().unwrap_or(0);
        if b[p..].starts_with(b"<!--") {
            i = find(b, p + 4, b"-->").map_or(len, |e| e + 3);
        } else if next == b'!' || next == b'?' || next == b'/' {
            // doctype, processing instruction, end tag or bogus comment
            i = find(b, p + 1, b">").map_or(len, |e| e + 1);
        } else if next.is_ascii_alphabetic() {
            let (name, attributes, end) = read_start_tag(html, p + 1);
            i = end;
            if !RAW_TEXT_TAGS.contains(&name.as_str()) {
                if name == "link" {
                    links.push(LinkTag { attributes });
                }
                continue;
            }
            let (content_end, after) = if name == "plaintext" {
                (len, len)
            } else {
                find_end_tag(b, i, name.as_bytes())
            };
            if name == "script" {
                let raw = &html[i..content_end];
                let content = raw
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace(",BootloaderConfig", ",");
                scripts.push(ScriptTag {
                    attributes,
                    content,
                });
            }
            i = after;
        } else {
            i = p + 1;
        }
    }
    (scripts, links)
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from > b.len() {
        return None;
    }
    b[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// Read a start tag beginning at the tag name. Returns (lowercase name, attributes, index after
/// the closing `>`).
fn read_start_tag(html: &str, start: usize) -> (String, AttributeMap, usize) {
    let b = html.as_bytes();
    let len = b.len();
    let mut i = start;
    while i < len && !is_space(b[i]) && b[i] != b'/' && b[i] != b'>' {
        i += 1;
    }
    let name = html[start..i].to_ascii_lowercase();
    let mut attrs = AttributeMap::new();
    loop {
        while i < len && (is_space(b[i]) || b[i] == b'/') {
            i += 1;
        }
        if i >= len {
            return (name, attrs, len);
        }
        if b[i] == b'>' {
            return (name, attrs, i + 1);
        }
        let key_start = i;
        // the first character may be '=' (spec: part of the name)
        i += 1;
        while i < len && !is_space(b[i]) && !matches!(b[i], b'/' | b'>' | b'=') {
            i += 1;
        }
        let key = html[key_start..i].to_ascii_lowercase();
        while i < len && is_space(b[i]) {
            i += 1;
        }
        let mut value = String::new();
        if i < len && b[i] == b'=' {
            i += 1;
            while i < len && is_space(b[i]) {
                i += 1;
            }
            if i < len && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                let ve = b[vs..].iter().position(|&c| c == q).map_or(len, |p| vs + p);
                value = unescape(&html[vs..ve]);
                i = (ve + 1).min(len);
            } else {
                let vs = i;
                while i < len && !is_space(b[i]) && b[i] != b'>' {
                    i += 1;
                }
                value = unescape(&html[vs..i]);
            }
        }
        attrs.insert(key, value);
    }
}

/// Find `</name` (case-insensitive) followed by whitespace, `/` or `>`. Returns (content end,
/// index after the end tag).
fn find_end_tag(b: &[u8], from: usize, name: &[u8]) -> (usize, usize) {
    let mut i = from;
    while let Some(p) = find(b, i, b"</") {
        let ns = p + 2;
        let ne = ns + name.len();
        if ne <= b.len()
            && b[ns..ne].eq_ignore_ascii_case(name)
            && b.get(ne)
                .is_none_or(|&c| is_space(c) || c == b'/' || c == b'>')
        {
            let after = find(b, ne, b">").map_or(b.len(), |e| e + 1);
            return (p, after);
        }
        i = p + 2;
    }
    (b.len(), b.len())
}

/// Unescape the HTML character references that appear in attribute values.
pub(crate) fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let end = rest[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .map_or(rest.len(), |e| e + 1);
        let entity = &rest[1..end];
        let decoded = if let Some(num) = entity.strip_prefix('#') {
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => num.parse::<u32>().ok(),
            };
            code.map(|c| char::from_u32(c).unwrap_or('\u{fffd}'))
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                _ => None,
            }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end..];
                if rest.starts_with(';') {
                    rest = &rest[1..];
                }
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_scripts_and_links() {
        let html = r#"<!DOCTYPE html><html><head>
<link rel="preload" href="https://static.xx.fbcdn.net/rsrc.php/v4/a.js?x=1&amp;y=2" as="script" crossorigin="anonymous" nonce="n"/>
<!-- <script>commented()</script> -->
<script id="envjson" type="application/json" nonce="n">{"routing_namespace":"fb_comet"}</script>
<style>a{content:"<script>no</script>"}</style>
<title>x <script>no</script></title>
<SCRIPT type=application/json data-sjs>{"require":[]}</SCRIPT >
<script src="https://static.xx.fbcdn.net/rsrc.php/v4/b.js" async></script>
<script>if (a < b && c) { x("</scripty>"); }
</script>
<noscript><script>no()</script></noscript>
<p>text with < sign <link rel=stylesheet href='c.css'>
<script>["X",BootloaderConfig,{}]</script>
<script>unterminated"#;
        let (scripts, links) = find_tags(html);
        let contents: Vec<&str> = scripts.iter().map(|s| s.content.as_str()).collect();
        assert_eq!(
            contents,
            vec![
                r#"{"routing_namespace":"fb_comet"}"#,
                r#"{"require":[]}"#,
                "",
                "if (a < b && c) { x(\"</scripty>\"); }\n",
                r#"["X",,{}]"#, // same blind replacement as MX
                "unterminated",
            ]
        );
        assert_eq!(scripts[0].attributes["id"], "envjson");
        assert_eq!(scripts[1].attributes["type"], "application/json");
        assert_eq!(scripts[1].attributes["data-sjs"], "");
        assert_eq!(
            scripts[2].attributes["src"],
            "https://static.xx.fbcdn.net/rsrc.php/v4/b.js"
        );
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].attributes["as"], "script");
        assert_eq!(
            links[0].attributes["href"],
            "https://static.xx.fbcdn.net/rsrc.php/v4/a.js?x=1&y=2"
        );
        assert_eq!(links[1].attributes["href"], "c.css");
    }

    #[test]
    fn garbage_does_not_panic() {
        for s in [
            "<",
            "<a",
            "<a b='",
            "<a b=",
            "<!--",
            "</",
            "<script",
            "<script>",
            "é<é>",
            "<x é=é>",
        ] {
            let _ = find_tags(s);
        }
    }

    #[test]
    fn entities() {
        assert_eq!(
            unescape("a&amp;b&lt;&#39;&#x41;&unknown;&"),
            "a&b<'A&unknown;&"
        );
        assert_eq!(unescape("&quot;x&quot"), "\"x\"");
    }
}
