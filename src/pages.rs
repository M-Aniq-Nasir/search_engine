fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn layout(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title><link rel="stylesheet" href="/static/style.css"></head>
<body>{body}
<script type="module">import init from "/static/pkg/autocomplete_wasm.js"; init();</script>
</body></html>"#
    )
}

fn form(q: &str) -> String {
    format!(
        r#"<form id="f" action="/search"><span class="box"><input id="q" name="q" size="50" maxlength="200" value="{}" autocomplete="off" autofocus><div id="s" hidden></div></span> <input type="submit" value="Boogle Search"></form>"#,
        escape(q)
    )
}

pub fn home() -> String {
    layout("Boogle", &format!("<center><h1>Boogle</h1>{}</center>", form("")))
}

pub fn results(q: &str, docs: &[[String; 4]], page: usize, more: bool, secs: f32) -> String {
    let mut html = format!(
        r#"<div class="top"><a class="logo" href="/">Boogle</a> {}</div><div class="bar">Page {page} for <b>{}</b> ({secs:.3} seconds)</div>"#,
        form(q),
        escape(q)
    );
    if docs.is_empty() {
        html.push_str("<p>Your search did not match any documents. Try fewer or different words.</p>");
    }
    let first = q.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    for [_, url, title, body] in docs {
        // Always http(s), so a stored "javascript:" URL cannot run.
        let href = if url.starts_with("http://") || url.starts_with("https://") {
            url.clone()
        } else {
            format!("http://{url}")
        };
        // Show text from just before the first query word.
        let hit = body.to_ascii_lowercase().find(&first).unwrap_or(0);
        let start = body[..hit].char_indices().rev().nth(60).map_or(0, |(i, _)| i);
        let snippet: String = body[start..].chars().take(180).collect();
        html.push_str(&format!(
            r#"<p class="r"><a href="{}">{}</a><br>{}...<br><span class="u">{}</span></p>"#,
            escape(&href),
            escape(if title.is_empty() { url } else { title }),
            escape(&snippet),
            escape(url)
        ));
    }
    let enc: String = q.bytes().map(|b| format!("%{b:02X}")).collect();
    let link = |p: usize, label: &str| format!(r#"<a href="/search?q={enc}&amp;page={p}">{label}</a> "#);
    if page > 1 {
        html.push_str(&link(page - 1, "Previous"));
    }
    if more {
        html.push_str(&link(page + 1, "Next"));
    }
    layout(&format!("{} - Boogle Search", escape(q)), &html)
}
