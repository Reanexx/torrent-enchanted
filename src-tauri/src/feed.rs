//! RSS and Atom feeds: reading them and deciding which items are wanted.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use quick_xml::{Reader, events::Event};
use serde::{Deserialize, Serialize};

const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Feed {
    pub url: String,
    /// Words the name must have; a word with a minus in front must not be there.
    pub words: String,
    pub label: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub link: String,
}

pub fn wanted(words: &str, title: &str) -> bool {
    let title = title.to_lowercase();
    words.to_lowercase().split_whitespace().all(|w| match w.strip_prefix('-') {
        Some(no) if !no.is_empty() => !title.contains(no),
        _ => title.contains(w),
    })
}

/// Only links the app may follow. Anything else, such as a file path, isn't a feed's business.
fn is_link(s: &str) -> bool {
    ["magnet:", "http://", "https://"].iter().any(|p| s.starts_with(p))
}

pub fn parse(xml: &str) -> Result<Vec<Item>> {
    let mut reader = Reader::from_str(xml);
    let mut items = vec![];
    let mut item: Option<Item> = None;
    // How sure we are that `link` is the torrent: a page, an unmarked file, a torrent.
    let mut sure = 0;
    let mut text = String::new();
    loop {
        let event = reader.read_event().context("this isn't a feed")?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                text.clear();
                let name = e.local_name();
                match name.as_ref() {
                    "item" | "entry" => {
                        item = Some(Item::default());
                        sure = 0;
                    }
                    "enclosure" | "link" => {
                        let get = |key: &str| {
                            let a = e.try_get_attribute(key).ok()??;
                            Some(a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned())
                        };
                        let url = get("url").or_else(|| get("href")).unwrap_or_default();
                        let torrent = get("type").is_some_and(|t| t.contains("bittorrent"))
                            || url.starts_with("magnet:");
                        let file = name.as_ref() == "enclosure" || get("rel").as_deref() == Some("enclosure");
                        let rank = if torrent { 3 } else { 1 + file as u8 };
                        if let Some(i) = &mut item
                            && is_link(&url)
                            && rank > sure
                        {
                            i.link = url;
                            sure = rank;
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) => text.push_str(&t.xml10_content()),
            Event::CData(t) => text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => text.push_str(quick_xml::escape::resolve_predefined_entity(r).unwrap_or(" ")),
            },
            Event::End(e) => {
                let value = std::mem::take(&mut text).trim().to_owned();
                match (e.local_name().as_ref(), &mut item) {
                    ("item" | "entry", _) => {
                        if let Some(mut i) = item.take()
                            && !i.link.is_empty()
                        {
                            if i.id.is_empty() {
                                i.id = i.link.clone();
                            }
                            items.push(i);
                        }
                    }
                    ("title", Some(i)) if i.title.is_empty() => i.title = value,
                    ("guid" | "id", Some(i)) => i.id = value,
                    ("link", Some(i)) if is_link(&value) && sure < 2 => {
                        sure = if value.starts_with("magnet:") { 3 } else { 1 };
                        i.link = value;
                    }
                    ("magnetURI", Some(i)) if value.starts_with("magnet:") => {
                        sure = 3;
                        i.link = value;
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(items)
}

pub async fn fetch(client: &librqbit::HttpClient, url: &str) -> Result<Vec<Item>> {
    let get = async {
        let mut r = client.get(url).send().await?.error_for_status()?;
        let mut body = vec![];
        while let Some(part) = r.chunk().await? {
            body.extend_from_slice(&part);
            if body.len() > MAX_BYTES {
                bail!("the feed is too big");
            }
        }
        anyhow::Ok(body)
    };
    let body = tokio::time::timeout(Duration::from_secs(30), get).await.context("timed out")??;
    parse(&String::from_utf8_lossy(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_kinds_of_feed() {
        let rss = r#"<?xml version="1.0"?><rss><channel><title>Site</title>
            <item><title>Tom &amp; Jerry</title><guid>1</guid><link>https://a.b/page</link>
              <enclosure url="https://a.b/1.torrent?a=1&amp;b=2" type="application/x-bittorrent"/></item>
            <item><title><![CDATA[Two]]></title><link>magnet:?xt=urn:btih:x&amp;dn=y</link></item>
            <item><title>Bad</title><link>C:\secret.torrent</link></item></channel></rss>"#;
        let items = parse(rss).unwrap();
        assert_eq!(items.len(), 2);
        let first = Item { id: "1".into(), title: "Tom & Jerry".into(), link: "https://a.b/1.torrent?a=1&b=2".into() };
        assert_eq!(items[0], first);
        assert_eq!((items[1].title.as_str(), items[1].id.as_str()), ("Two", "magnet:?xt=urn:btih:x&dn=y"));

        let atom = r#"<feed><title>Site</title><entry><title>One</title><id>7</id>
            <link href="https://a.b/page"/><link rel="enclosure" href="https://a.b/1.torrent"/></entry></feed>"#;
        assert_eq!(parse(atom).unwrap()[0].link, "https://a.b/1.torrent");
        assert!(parse("<a><b></a>").is_err());
    }

    #[test]
    fn words_choose_items() {
        assert!(wanted("", "anything"));
        assert!(wanted("ubuntu AMD64 -beta", "Ubuntu 26.04 amd64"));
        assert!(!wanted("ubuntu -beta", "Ubuntu 26.04 Beta"));
        assert!(!wanted("fedora", "Ubuntu"));
    }
}
