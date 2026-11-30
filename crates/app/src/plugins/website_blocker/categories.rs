//! Built-in categories of the website blocker, switched on/off from the plugin page (plugin
//! settings `cat_*`, so switching one off waits 24 h like the plugin's other parts).
//!
//! Each category rules its own sites: if the user's settings.toml also lists them (older
//! templates did), the category switch wins.

pub struct Category {
    /// Plugin setting key.
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    /// On by default.
    pub default: bool,
    /// Blocked in /etc/hosts (every app); otherwise blanked in Brave only.
    pub system: bool,
    pub sites: &'static [&'static str],
}

pub const CATEGORIES: &[Category] = &[
    Category { key: "cat_adult", label: "Adultos", help: "Sitios porno, cams y similares · todo el sistema", default: false, system: true, sites: ADULT },
    Category { key: "cat_gambling", label: "Apuestas", help: "Casas de apuestas y casinos · todo el sistema", default: false, system: true, sites: GAMBLING },
    Category { key: "cat_youtube", label: "YouTube", help: "youtube.com en Brave (la música de Fragua sigue funcionando)", default: false, system: false, sites: YOUTUBE },
    Category { key: "cat_social", label: "Redes sociales", help: "Facebook, Instagram, TikTok, Reddit, Threads… en Brave", default: false, system: false, sites: SOCIAL },
];

const YOUTUBE: &[&str] = &["youtube.com", "youtu.be", "m.youtube.com"];

const SOCIAL: &[&str] = &[
    "facebook.com",
    "m.facebook.com",
    "web.facebook.com",
    "fb.com",
    "messenger.com",
    "instagram.com",
    "i.instagram.com",
    "tiktok.com",
    "threads.net",
    "threads.com",
    "reddit.com",
    "old.reddit.com",
    "snapchat.com",
    "tumblr.com",
    "twitch.tv",
    "kick.com",
    "bsky.app",
];

const ADULT: &[&str] = &[
    "pornhub.com",
    "es.pornhub.com",
    "pornhub.org",
    "pornhubpremium.com",
    "xvideos.com",
    "xvideos2.com",
    "xvideos.es",
    "xvideos-cdn.com",
    "xnxx.com",
    "xnxx.es",
    "xnxx.tv",
    "xhamster.com",
    "es.xhamster.com",
    "xhamster.desi",
    "xhamster2.com",
    "xhamster3.com",
    "xhamsterlive.com",
    "redtube.com",
    "youporn.com",
    "tube8.com",
    "thumbzilla.com",
    "spankbang.com",
    "es.spankbang.com",
    "eporner.com",
    "youjizz.com",
    "tnaflix.com",
    "beeg.com",
    "porn.com",
    "porntrex.com",
    "motherless.com",
    "hqporner.com",
    "txxx.com",
    "upornia.com",
    "hclips.com",
    "drtuber.com",
    "sunporno.com",
    "4tube.com",
    "porntube.com",
    "fuq.com",
    "pornone.com",
    "daftsex.com",
    "ixxx.com",
    "porn300.com",
    "porndig.com",
    "anyporn.com",
    "pornhat.com",
    "redgifs.com",
    "erome.com",
    "fapello.com",
    "thothub.to",
    "sxyprn.com",
    "onlyfans.com",
    "fansly.com",
    "manyvids.com",
    "clips4sale.com",
    "iwantclips.com",
    "chaturbate.com",
    "es.chaturbate.com",
    "stripchat.com",
    "es.stripchat.com",
    "bongacams.com",
    "livejasmin.com",
    "cam4.com",
    "camsoda.com",
    "myfreecams.com",
    "flirt4free.com",
    "brazzers.com",
    "realitykings.com",
    "bangbros.com",
    "naughtyamerica.com",
    "mofos.com",
    "digitalplayground.com",
    "teamskeet.com",
    "vixen.com",
    "blacked.com",
    "tushy.com",
    "rule34.xxx",
    "rule34.paheal.net",
    "gelbooru.com",
    "e-hentai.org",
    "exhentai.org",
    "nhentai.net",
    "hanime.tv",
    "hentaihaven.xxx",
    "hentai2read.com",
    "literotica.com",
    "imagefap.com",
    "efukt.com",
    "heavy-r.com",
    "poringa.net",
    "cumlouder.com",
    "serviporno.com",
    "pornoeggs.com",
    "noodlemagazine.com",
];

const GAMBLING: &[&str] = &[
    "betplay.com.co",
    "wplay.co",
    "rushbet.co",
    "codere.com.co",
    "yajuego.co",
    "zamba.co",
    "betsson.co",
    "sportium.com.co",
    "luckia.co",
    "rivalo.co",
    "megapuesta.co",
    "colbet.co",
    "betano.co",
    "bet365.com",
    "betfair.com",
    "williamhill.com",
    "pokerstars.com",
    "888casino.com",
    "888poker.com",
    "888sport.com",
    "1xbet.com",
    "betway.com",
    "stake.com",
    "stake.us",
    "bwin.com",
    "draftkings.com",
    "fanduel.com",
    "betano.com",
    "betmgm.com",
    "roobet.com",
    "bc.game",
    "betsafe.com",
    "unibet.com",
    "pinnacle.com",
    "bovada.lv",
    "partypoker.com",
    "ggpoker.com",
    "casino.com",
    "leovegas.com",
    "mrgreen.com",
    "betsson.com",
    "codere.com",
    "sportingbet.com",
    "betwinner.com",
    "melbet.com",
    "22bet.com",
    "mostbet.com",
    "parimatch.com",
    "betcris.com",
    "caliente.mx",
    "rojabet.com",
    "jugabet.com",
];

/// "https://www.X.com/path" → "x.com".
pub fn bare(raw: &str) -> String {
    let mut d = raw.trim().to_ascii_lowercase();
    if let Some((_, rest)) = d.split_once("://") {
        d = rest.to_string();
    }
    let d = d.split(['/', ':', '?', '#']).next().unwrap_or("").trim_matches('.');
    d.strip_prefix("www.").unwrap_or(d).to_string()
}

/// Whether `site` belongs to a built-in category.
pub fn is_category_site(site: &str) -> bool {
    let b = bare(site);
    CATEGORIES.iter().any(|c| c.sites.contains(&b.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_clean() {
        assert!(ADULT.len() > 50 && GAMBLING.len() > 30);
        for c in CATEGORIES {
            for s in c.sites {
                assert_eq!(bare(s), *s, "{s} must be a bare lowercase domain");
            }
        }
        assert!(is_category_site("https://www.Pornhub.com/x"));
        assert!(is_category_site("bet365.com") && !is_category_site("x.com"));
    }
}
