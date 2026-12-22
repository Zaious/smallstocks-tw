use crate::calendar;
use crate::daily;
use crate::intraday;
use chrono::{Datelike, FixedOffset, NaiveDateTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf};

pub fn now() -> i64 {
    Utc::now().timestamp_millis()
}
pub fn local(ms: i64) -> chrono::DateTime<FixedOffset> {
    FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .timestamp_millis_opt(ms)
        .single()
        .unwrap()
}
pub fn trading(ms: i64) -> bool {
    let t = local(ms);
    let m = t.hour() * 60 + t.minute();
    t.weekday().number_from_monday() <= 5 && (540..810).contains(&m)
}
fn num(v: &Value) -> Option<f64> {
    let n = v.as_f64().or_else(|| v.as_str()?.parse().ok())?;
    (n.is_finite() && n > 0.).then_some(n)
}
/// US tickers start with a letter; Taiwan codes start with a digit and the two index codes are
/// lowercase (t00, o00).
pub fn is_us(code: &str) -> bool {
    code.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_uppercase() || *b == b'^')
}
/// The index codes the app watches: TAIEX and the TPEx index, and the US indices (^SOX…).
pub fn is_index(code: &str) -> bool {
    matches!(code, "t00" | "o00") || crate::us::is_index(code)
}
/// How an alert names its symbol: code and name for a stock; an index by its name alone, because
/// t00 and o00 are source codes nobody trades by.
fn label(q: &Quote) -> String {
    if is_index(&q.symbol) && !q.name.is_empty() {
        q.name.clone()
    } else {
        format!("{} {}", q.symbol, q.name)
    }
}
/// A value as an alert writes it: percents with two decimals and their sign, prices without the
/// zeros the list does not show either (998, 59.45), so a one-line notice keeps its threshold.
fn amount(value: f64, percent: bool) -> String {
    let text = format!("{value:.2}");
    if percent {
        return text + "%";
    }
    text.trim_end_matches('0').trim_end_matches('.').into()
}
/// The watchlist keeps Taiwan first and US after, each in the user's own order,
/// so prices in 元 and 美元 never interleave and the UI can draw one divider.
pub fn grouped(codes: Vec<String>) -> Vec<String> {
    let (us, tw): (Vec<String>, Vec<String>) = codes.into_iter().partition(|c| is_us(c));
    tw.into_iter().chain(us).collect()
}

pub fn symbol(s: &str) -> Option<String> {
    let s = s.trim().to_uppercase();
    if matches!(s.as_str(), "大盤" | "加權" | "加權指數" | "T00") {
        return Some("t00".into());
    }
    if matches!(s.as_str(), "櫃買" | "櫃買指數" | "O00") {
        return Some("o00".into());
    }
    // US indices by name (費半) or code (^SOX); only the ones the app lists.
    if s.starts_with('^') {
        return crate::us::is_index(&s).then_some(s);
    }
    if !s.is_ascii() {
        if let Some(code) = crate::us::index_alias(&s) {
            return Some(code);
        }
    }
    let s = s.trim_end_matches(".TWO").trim_end_matches(".TW");
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        return ((4..=6).contains(&digits)
            && (s.len() == digits
                || s.len() == digits + 1 && s.as_bytes()[digits].is_ascii_uppercase()))
        .then(|| s.to_owned());
    }
    // A US ticker: 1-5 letters, optionally a share class (BRK.B or BRK-B, kept as Yahoo's BRK-B).
    let us = s.replace('.', "-");
    let mut parts = us.split('-');
    let base = parts.next().unwrap_or("");
    let letters = |p: &str, max: usize| {
        (1..=max).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_uppercase())
    };
    let class = parts.next();
    (letters(base, 5) && class.is_none_or(|c| letters(c, 2)) && parts.next().is_none())
        .then_some(us)
}
pub fn mis_url(codes: &[String]) -> String {
    let channels: Vec<String> = codes
        .iter()
        .flat_map(|c| match c.as_str() {
            "t00" => vec!["tse_t00.tw".into()],
            "o00" => vec!["otc_o00.tw".into()],
            _ => vec![format!("tse_{c}.tw"), format!("otc_{c}.tw")],
        })
        .collect();
    let mut url =
        reqwest::Url::parse("https://mis.twse.com.tw/stock/api/getStockInfo.jsp").unwrap();
    url.query_pairs_mut()
        .append_pair("ex_ch", &channels.join("|"))
        .append_pair("json", "1")
        .append_pair("delay", "0")
        .append_pair("_", &now().to_string());
    url.into()
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub symbol: String,
    pub name: String,
    pub price: Option<f64>,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub previous: Option<f64>,
    pub change_percent: Option<f64>,
    /// Average of the best bid and ask of the same snapshot. An order-book value, not a trade.
    pub mid: Option<f64>,
    pub mid_change_percent: Option<f64>,
    /// When the last trade happened (the source's own `trade` block), if it said.
    pub trade_at: Option<i64>,
    /// The day's highest and lowest trade price so far, from the same snapshot.
    pub day_high: Option<f64>,
    pub day_low: Option<f64>,
    pub source_at: i64,
    pub received_at: i64,
    pub date: String,
    pub source: String,
    /// "tw" or "us". Older saved quotes have none: Taiwan.
    #[serde(default = "tw_market")]
    pub market: String,
    /// The exchange's UTC offset in seconds: whose calendar day `date` and the freshness check use.
    #[serde(default = "tw_offset")]
    pub utc_offset: i32,
}
fn tw_market() -> String {
    "tw".into()
}
fn tw_offset() -> i32 {
    8 * 3600
}
/// The calendar day at `ms` on the quote's own exchange (Taipei, or New York for US quotes).
pub fn exchange_day(ms: i64, q: &Quote) -> String {
    FixedOffset::east_opt(q.utc_offset)
        .unwrap_or_else(|| FixedOffset::east_opt(8 * 3600).unwrap())
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y%m%d").to_string())
        .unwrap_or_default()
}
/// Stock snapshots from the source arrive about every one to two minutes, so a quote stays usable
/// for three minutes; older than that it is stale and cannot start or complete a crossing.
pub const FRESH_MS: i64 = 180_000;
/// How far a source time may lie ahead of this computer's clock and still count. Computer clocks
/// drift (one test machine ran ten seconds slow), and a few seconds' difference must not stop
/// monitoring; a minute is still far too little for a wrong day or an out-of-order reply.
pub const CLOCK_SLACK_MS: i64 = 60_000;
pub fn parse_mis(v: &Value, received: i64) -> Result<Vec<Quote>, String> {
    if v["rtcode"].as_str() != Some("0000") {
        return Err("行情來源未回傳成功狀態".into());
    }
    let rows = v["msgArray"].as_array().ok_or("行情格式不符")?;
    let mut out = Vec::new();
    for r in rows {
        let Some(code) = r["c"].as_str().and_then(symbol) else {
            continue;
        };
        let date = r["d"].as_str().unwrap_or("");
        let time = r["t"].as_str().unwrap_or("");
        let stamp = NaiveDateTime::parse_from_str(&format!("{date} {time}"), "%Y%m%d %H:%M:%S")
            .ok()
            .and_then(|t| {
                FixedOffset::east_opt(28800)?
                    .from_local_datetime(&t)
                    .single()
            })
            .map(|t| t.timestamp_millis());
        let Some(stamp) = stamp else { continue };
        // Missing trade stays missing: order book and previous close never become a trade.
        // z is the trade price of this snapshot only and is "-" between trades. The official MIS
        // site then reads the last trade from the response's `trade` block; so do we. Only a real
        // trade ever fills `price`: the order book never does.
        let trade = &r["trade"];
        let price = num(&r["z"]).or_else(|| num(&trade["z"]));
        let trade_at = trade["t"]
            .as_str()
            .filter(|_| price.is_some())
            .and_then(|t| {
                NaiveDateTime::parse_from_str(&format!("{date} {t}"), "%Y%m%d %H:%M:%S").ok()
            })
            .and_then(|t| {
                FixedOffset::east_opt(28800)?
                    .from_local_datetime(&t)
                    .single()
            })
            .map(|t| t.timestamp_millis());
        let previous = num(&r["y"]);
        let level = |k: &str| {
            r[k].as_str()
                .and_then(|s| s.split('_').next())
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n > 0.)
        };
        let bid = level("b");
        let ask = level("a");
        // Only a sane two-sided book gives a mid; a locked or empty side (limit up or down) gives none.
        let mid = bid
            .zip(ask)
            .filter(|(b, a)| b <= a)
            .map(|(b, a)| (b + a) / 2.);
        out.push(Quote {
            symbol: code,
            name: r["n"].as_str().unwrap_or("").into(),
            price,
            bid,
            ask,
            previous,
            change_percent: price.zip(previous).map(|(p, y)| (p / y - 1.) * 100.),
            mid,
            mid_change_percent: mid.zip(previous).map(|(m, y)| (m / y - 1.) * 100.),
            trade_at,
            day_high: num(&r["h"]),
            day_low: num(&r["l"]),
            source_at: stamp,
            received_at: received,
            date: date.into(),
            source: "TWSE MIS".into(),
            market: "tw".into(),
            utc_offset: 8 * 3600,
        });
    }
    Ok(out)
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_always_on_top")]
    pub always_on_top: bool,
    #[serde(default)]
    pub show_codes: bool,
    /// Ask GitHub once per launch whether a newer version exists. On by default, switchable.
    #[serde(default = "default_update_check")]
    pub update_check: bool,
    #[serde(default = "default_row_display")]
    pub row_display: String,
    pub appearance: String,
    pub paused: bool,
    pub refresh_seconds: u64,
    /// Main window opacity in percent while the pointer is elsewhere; 100 is solid.
    #[serde(default = "default_opacity")]
    pub opacity: u8,
}
fn default_row_display() -> String {
    "numbers".into()
}
fn default_always_on_top() -> bool {
    true
}
fn default_update_check() -> bool {
    true
}
fn default_opacity() -> u8 {
    100
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            always_on_top: true,
            show_codes: false,
            update_check: true,
            row_display: default_row_display(),
            appearance: "small".into(),
            paused: false,
            refresh_seconds: 15,
            opacity: 100,
        }
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub symbol: String,
    pub metric: String,
    pub direction: String,
    pub threshold: f64,
    pub channel: String,
    pub repeat: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_value: Option<f64>,
    #[serde(default)]
    pub last_at: Option<i64>,
    #[serde(default)]
    pub last_day: Option<String>,
    /// The day high and low (in the rule's unit) at the last update, to notice a touch between two
    /// updates.
    #[serde(default)]
    pub last_high: Option<f64>,
    #[serde(default)]
    pub last_low: Option<f64>,
    #[serde(default)]
    pub fired_day: Option<String>,
    /// Rapid-move rules (metric "move"): how many minutes back the move is measured. None for
    /// every other metric.
    #[serde(default)]
    pub window_minutes: Option<u32>,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub rule_id: String,
    pub symbol: String,
    pub text: String,
    pub source_at: i64,
    pub detected_at: i64,
    pub channel: String,
    pub value: f64,
    pub threshold: f64,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    #[serde(default)]
    pub intraday_cache: HashMap<String, intraday::Series>,
    #[serde(default)]
    pub local_intraday: HashMap<String, intraday::Series>,
    #[serde(default)]
    pub daily_cache: HashMap<String, daily::Series>,
    /// Official TWSE open/closed calendar by year, kept so a restart on a holiday knows it.
    #[serde(default)]
    pub calendars: HashMap<String, calendar::Calendar>,
    #[serde(default)]
    pub watchlist: Vec<String>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub events: Vec<Event>,
}
#[derive(Clone)]
pub struct Core {
    pub intraday_queue: std::collections::VecDeque<String>,
    pub intraday_pending: std::collections::HashSet<String>,
    pub intraday_errors: HashMap<String, (String, i64)>,
    pub last_intraday_save: i64,
    pub daily_queue: std::collections::VecDeque<(String, String)>,
    pub daily_pending: std::collections::HashSet<String>,
    pub daily_errors: HashMap<String, (String, i64)>,
    pub calendar_errors: HashMap<i32, (String, i64)>,
    pub saved: Saved,
    pub quotes: HashMap<String, Quote>,
    /// The trade prices this app saw in about the last hour, per symbol: what rapid-move rules
    /// measure against. Memory only, so after a start a rule waits until it has a full window.
    pub recent: HashMap<String, std::collections::VecDeque<(i64, f64)>>,
    /// The US regular session the source last reported; None until the first US reply.
    pub us_session: Option<crate::us::Session>,
    /// Pre-market start and after-hours end around that session (ms), from the same reply.
    pub us_hours: Option<(i64, i64)>,
    /// Pre-market and after-hours prices per symbol: display only, never quotes or alerts.
    pub us_extended: HashMap<String, crate::us::Extended>,
    pub us_next_poll: i64,
    pub us_last_fetch: Option<i64>,
    pub us_error: Option<String>,
    pub us_failures: u32,
    pub path: PathBuf,
    pub demo: bool,
    pub error: Option<String>,
    pub last_fetch: Option<i64>,
    pub failures: u32,
    pub next_poll: i64,
    pub revision: u64,
    pub config_revision: u64,
    pub notices_hidden: bool,
    pub privacy_shortcut_error: Option<String>,
}
impl Core {
    pub fn load(path: PathBuf, demo: bool) -> Result<Self, String> {
        let mut saved: Saved = if path.exists() {
            serde_json::from_slice(&std::fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| format!("設定檔無法讀取，已保留原檔：{e}"))?
        } else {
            Saved {
                watchlist: vec!["t00".into(), "2330".into(), "0050".into()],
                ..Default::default()
            }
        };
        saved.watchlist = grouped(std::mem::take(&mut saved.watchlist));
        for r in &mut saved.rules {
            r.last_value = None;
            r.last_at = None;
            r.last_day = None;
            r.last_high = None;
            r.last_low = None;
        }
        Ok(Self {
            intraday_queue: Default::default(),
            intraday_pending: Default::default(),
            intraday_errors: Default::default(),
            last_intraday_save: 0,
            daily_queue: Default::default(),
            daily_pending: Default::default(),
            daily_errors: Default::default(),
            calendar_errors: Default::default(),
            saved,
            quotes: HashMap::new(),
            recent: HashMap::new(),
            us_session: None,
            us_hours: None,
            us_extended: HashMap::new(),
            us_next_poll: 0,
            us_last_fetch: None,
            us_error: None,
            us_failures: 0,
            path,
            demo,
            error: None,
            last_fetch: None,
            failures: 0,
            next_poll: 0,
            revision: 0,
            config_revision: 0,
            notices_hidden: false,
            privacy_shortcut_error: None,
        })
    }
    pub fn persist(&self) -> Result<(), String> {
        let temp = self.path.with_extension("tmp");
        std::fs::write(
            &temp,
            serde_json::to_vec_pretty(&self.saved).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(temp, &self.path).map_err(|e| e.to_string())
    }
    /// Name of the calendar closure on this Taipei date, if the official calendar lists one.
    fn closure_on(&self, ms: i64) -> Option<&calendar::Closure> {
        let day = local(ms);
        self.saved
            .calendars
            .get(&day.year().to_string())?
            .closures
            .iter()
            .find(|c| c.date == day.format("%Y-%m-%d").to_string())
    }
    /// Whether the US regular session the source reported is running at `ms`.
    pub fn us_open(&self, ms: i64) -> bool {
        self.us_session.is_some_and(|s| s.start <= ms && ms < s.end)
    }
    /// When to ask for US quotes again: every refresh during the session (and the ten minutes
    /// before it), every ten minutes otherwise, so the close and the next session stay known.
    pub fn us_interval(&self, ms: i64) -> i64 {
        let near = self
            .us_session
            .is_some_and(|s| s.start - 10 * 60_000 <= ms && ms < s.end + 5 * 60_000);
        let refresh = self.saved.settings.refresh_seconds as i64 * 1000;
        if near || self.us_session.is_none() {
            refresh
        } else if self.us_hours.is_some_and(|(s, e)| s <= ms && ms < e) {
            // Pre-market and after-hours: a minute is enough for a price that is only shown.
            refresh.max(60_000)
        } else {
            600_000
        }
    }
    /// Session hours on a weekday that the official calendar does not mark as closed.
    pub fn market_open(&self, ms: i64) -> bool {
        trading(ms) && self.closure_on(ms).is_none()
    }
    /// When polling the source is worthwhile: a little before the open (08:55) until three minutes
    /// after the delayed-close limit (13:33), on a weekday the calendar does not close. The final
    /// 13:30 closing price and any postponed close are only published after the session ends.
    pub fn polling_window(&self, ms: i64) -> bool {
        let day = local(ms);
        let minutes = day.hour() * 60 + day.minute();
        day.weekday().number_from_monday() <= 5
            && (535..816).contains(&minutes)
            && self.closure_on(ms).is_none()
    }
    /// Why a weekday session is closed (holiday name), for the status line.
    pub fn closed_reason(&self, ms: i64) -> Option<String> {
        let day = local(ms);
        (day.weekday().number_from_monday() <= 5)
            .then(|| self.closure_on(ms).map(|c| c.name.clone()))
            .flatten()
    }
    fn calendar_view(&self) -> Value {
        let year = local(now()).year();
        json!({
            "years": self.saved.calendars.keys().collect::<Vec<_>>(),
            "currentYearLoaded": self.saved.calendars.contains_key(&year.to_string()),
            "error": self.calendar_errors.get(&year).map(|(e, _)| e),
        })
    }
    /// Years whose calendar should be fetched now: missing (retry after an hour), older than six
    /// hours, or refreshed once at 08:30-09:00 on a weekday so a same-day announcement is seen.
    pub fn calendar_due(&self, at: i64) -> Vec<i32> {
        let day = local(at);
        let this_year = day.year();
        let mut years = vec![this_year];
        if day.month() >= 11 {
            years.push(this_year + 1);
        }
        let minutes = day.hour() * 60 + day.minute();
        let pre_open = day.weekday().number_from_monday() <= 5 && (510..540).contains(&minutes);
        let today_pre_open = at - (minutes as i64 - 510) * 60_000 - day.second() as i64 * 1000;
        years
            .into_iter()
            .filter(|y| {
                if self
                    .calendar_errors
                    .get(y)
                    .is_some_and(|(_, t)| at - t < 3_600_000)
                {
                    return false;
                }
                match self.saved.calendars.get(&y.to_string()) {
                    None => true,
                    Some(c) => {
                        at - c.fetched_at >= 6 * 3_600_000
                            || (*y == this_year && pre_open && c.fetched_at < today_pre_open)
                    }
                }
            })
            .collect()
    }
    /// Extended-hours prices still inside their window, while the regular session is shut.
    fn extended_view(&self) -> HashMap<&String, &crate::us::Extended> {
        let at = now();
        if self.demo || self.us_open(at) {
            return HashMap::new();
        }
        self.us_extended
            .iter()
            .filter(|(c, e)| at < e.until && self.saved.watchlist.contains(*c))
            .collect()
    }
    pub fn snapshot(&self) -> Value {
        let months = daily::months(now());
        let summaries: HashMap<String, Value> = self
            .saved
            .watchlist
            .iter()
            .map(|c| (c.clone(), self.daily_view(c, &months)))
            .collect();
        let intraday: HashMap<String, Value> = self
            .saved
            .watchlist
            .iter()
            .map(|c| (c.clone(), self.intraday_view(c)))
            .collect();
        json!({"watchlist":self.saved.watchlist,"settings":self.saved.settings,"privacyShortcutError":self.privacy_shortcut_error,"rules":self.saved.rules,"events":self.saved.events,"quotes":self.quotes,"demo":self.demo,"error":self.error,"lastFetch":self.last_fetch,"nextPoll":self.next_poll,"marketOpen":self.market_open(now()),"marketClosedReason":self.closed_reason(now()),"usMarketOpen":self.us_open(now()),"usSession":self.us_session.map(|s| json!({"start":s.start,"end":s.end})),"usLastFetch":self.us_last_fetch,"usExtended":self.extended_view(),"usError":self.us_error,"calendar":self.calendar_view(),"revision":self.revision,"now":now(),"dailySummaries":summaries,"intraday":intraday})
    }
    pub fn queue_intraday(&mut self, code: &str) {
        if self.demo {
            return; // intraday_view draws the demo's line; nothing to fetch
        }
        let at = now();
        let fresh = self
            .saved
            .intraday_cache
            .get(code)
            .is_some_and(|s| s.date == intraday::day(at) && at - s.fetched_at < 60_000);
        let cooldown = self
            .intraday_errors
            .get(code)
            .is_some_and(|(_, t)| at - t < 300_000);
        if !fresh
            && !cooldown
            && !self.intraday_pending.contains(code)
            && self.intraday_queue.len() < 32
        {
            self.intraday_pending.insert(code.into());
            self.intraday_queue.push_back(code.into());
        }
    }
    pub fn intraday_view(&self, code: &str) -> Value {
        if self.demo {
            // Drawn from the quote on screen, so that a row's line and its percent always agree.
            let last = self.quotes.get(code).and_then(|q| q.price);
            return json!({"series":intraday::demo_series(code, last),"pending":false,"error":null,"demo":true});
        }
        let date = intraday::day(now());
        let external = self
            .saved
            .intraday_cache
            .get(code)
            .filter(|s| s.date == date || is_us(code));
        let series = external.or_else(|| {
            self.saved
                .local_intraday
                .get(code)
                .filter(|s| s.date == date)
        });
        json!({"series":series,"pending":self.intraday_pending.contains(code),"error":self.intraday_errors.get(code).map(|(e,_)|e),"demo":self.demo})
    }
    fn record_intraday(&mut self, q: &Quote, at: i64) {
        if !self.demo
            && (!intraday::session(q.source_at)
                || q.date != intraday::day(at)
                || at - q.source_at > 60_000
                || q.source_at > at + CLOCK_SLACK_MS)
        {
            return;
        }
        let Some(price) = q.price else { return };
        let series = self
            .saved
            .local_intraday
            .entry(q.symbol.clone())
            .or_insert_with(|| intraday::Series {
                symbol: q.symbol.clone(),
                date: q.date.clone(),
                source: "本機 MIS 觀測（局部）".into(),
                fetched_at: at,
                partial: true,
                points: Vec::new(),
            });
        if series.date != q.date {
            series.date = q.date.clone();
            series.points.clear();
        }
        let point = intraday::Point {
            at: q.source_at,
            price: Some(price),
        };
        match series.points.last_mut() {
            Some(last) if last.at > point.at => return,
            Some(last) if last.at / 60000 == point.at / 60000 => *last = point,
            _ => series.points.push(point),
        }
        series.fetched_at = at;
        series.points.truncate(300);
    }
    pub fn queue_daily(&mut self, code: &str, month: &str) {
        let key = format!("{code}:{month}");
        let at = now();
        let ttl = if month == daily::months(at)[0] {
            3_600_000
        } else {
            86_400_000
        };
        let fresh = self.saved.daily_cache.get(&key).is_some_and(|s| {
            at - s.fetched_at < ttl
                && !(local(at).hour() >= 15
                    && local(s.fetched_at).date_naive() == local(at).date_naive()
                    && local(s.fetched_at).hour() < 15)
        });
        let cooldown = self
            .daily_errors
            .get(&key)
            .is_some_and(|(_, t)| at - t < 300_000);
        if !fresh && !cooldown && !self.daily_pending.contains(&key) && self.daily_queue.len() < 64
        {
            self.daily_pending.insert(key);
            self.daily_queue.push_back((code.into(), month.into()));
        }
    }
    pub fn daily_view(&self, code: &str, months: &[String]) -> Value {
        let mut days = Vec::new();
        let mut sources = Vec::new();
        let mut fetched_at = 0;
        let mut pending = false;
        let mut errors = Vec::new();
        for m in months {
            let key = format!("{code}:{m}");
            pending |= self.daily_pending.contains(&key);
            if let Some(s) = self.saved.daily_cache.get(&key) {
                days.extend(s.days.clone());
                fetched_at = fetched_at.max(s.fetched_at);
                if !sources.contains(&s.source) {
                    sources.push(s.source.clone())
                }
            }
            if let Some((e, _)) = self.daily_errors.get(&key) {
                errors.push(e.clone())
            }
        }
        days.sort_by(|a, b| a.date.cmp(&b.date));
        days.dedup_by(|a, b| a.date == b.date);
        // Cached current-day data must not leak into a new day's pre-close view after clock changes.
        let today = local(now());
        days.retain(|d| {
            d.date < today.format("%Y-%m-%d").to_string()
                || d.date == today.format("%Y-%m-%d").to_string() && today.hour() >= 15
                || self.demo
        });
        if months.len() > 1 && days.len() > 20 {
            days.drain(..days.len() - 20);
        }
        json!({"symbol":code,"days":days,"sources":sources,"fetchedAt":fetched_at,"pending":pending,"error":errors.first(),"demo":self.demo})
    }
    pub fn execute(&mut self, tool: &str, args: Value) -> Result<Value, String> {
        if tool == "get_status" {
            if self.saved.settings.row_display == "trend" && (self.market_open(now()) || self.demo)
            {
                for c in self.saved.watchlist.clone() {
                    if !is_us(&c) {
                        self.queue_intraday(&c)
                    }
                }
            }
            // Daily rows for the closed view, each market on its own session.
            let tw_closed = !self.market_open(now()) || self.demo;
            let us_closed = !self.us_open(now()) || self.demo;
            let months = daily::months(now());
            for c in self.saved.watchlist.clone() {
                if if is_us(&c) { us_closed } else { tw_closed } {
                    for m in &months {
                        self.queue_daily(&c, m)
                    }
                }
            }
            return Ok(self.snapshot());
        }
        if tool == "get_intraday_history" {
            let code = args["symbol"]
                .as_str()
                .and_then(symbol)
                .ok_or("需要台股代號")?;
            if !self.saved.watchlist.contains(&code) {
                return Err("請先將標的加入自選，再讀取分鐘線".into());
            }
            if is_us(&code) {
                return Ok(self.intraday_view(&code));
            }
            self.queue_intraday(&code);
            return Ok(self.intraday_view(&code));
        }
        if tool == "get_daily_history" {
            let code = args["symbol"]
                .as_str()
                .and_then(symbol)
                .ok_or("需要股票代號")?;
            let month = args["month"].as_str().ok_or("需要 YYYY-MM 月份")?;
            if !daily::valid_month(month) {
                return Err("月份需介於 2000-01 與本月之間".into());
            }
            self.queue_daily(&code, month);
            return Ok(self.daily_view(&code, &[month.into()]));
        }
        if tool == "list_events" {
            return Ok(json!(self.saved.events));
        }
        if tool == "list_rules" {
            return Ok(json!(self.saved.rules));
        }
        if tool == "export_backup" {
            // The user's own choices only; quotes, charts and calendars are fetched again.
            let rules: Vec<Value> = self
                .saved
                .rules
                .iter()
                .map(|r| {
                    json!({"symbol":r.symbol,"metric":r.metric,"direction":r.direction,
                        "threshold":r.threshold,"channel":r.channel,"repeat":r.repeat,
                        "enabled":r.enabled,"windowMinutes":r.window_minutes})
                })
                .collect();
            return Ok(json!({
                "format": BACKUP_FORMAT,
                "version": 1,
                "app": env!("CARGO_PKG_VERSION"),
                "exportedAt": now(),
                "watchlist": self.saved.watchlist,
                "settings": self.saved.settings,
                "rules": rules,
                "events": self.saved.events,
            }));
        }
        let mut next = self.clone();
        match tool {
            "set_watchlist" => {
                let raw = args["symbols"].as_array().ok_or("需要 symbols 陣列")?;
                if raw.len() > 30 {
                    return Err("首版最多監看 30 檔".into());
                }
                let mut codes = Vec::new();
                for s in raw {
                    let c = s.as_str().and_then(symbol).ok_or("請使用有效的股票代號")?;
                    if !codes.contains(&c) {
                        codes.push(c)
                    }
                }
                if next
                    .saved
                    .rules
                    .iter()
                    .any(|r| r.enabled && !codes.contains(&r.symbol))
                {
                    return Err("請先停用或刪除該股票的規則，再移除自選".into());
                }
                next.saved.watchlist = grouped(codes);
                let watched = next.saved.watchlist.clone();
                next.saved.intraday_cache.retain(|c, _| watched.contains(c));
                next.saved.local_intraday.retain(|c, _| watched.contains(c));
                next.last_fetch = None;
                let watched = next.saved.watchlist.clone();
                next.quotes.retain(|c, _| watched.contains(c));
                next.next_poll = 0;
            }
            // Desktop only (the quick-setup box): adds symbols and their alerts in one step, so a
            // bad line leaves everything as it was. Re-adding the same alert does not duplicate it.
            "add_setup" => {
                let raw = args["symbols"].as_array().ok_or("需要 symbols 陣列")?;
                let mut codes = next.saved.watchlist.clone();
                for s in raw {
                    let c = s
                        .as_str()
                        .and_then(symbol)
                        .ok_or("清單裡有無效的股票代號")?;
                    if !codes.contains(&c) {
                        codes.push(c)
                    }
                }
                if codes.len() > 30 {
                    return Err(format!("自選最多 30 檔，加入後會有 {} 檔", codes.len()));
                }
                next.saved.watchlist = grouped(codes);
                for r in args["rules"].as_array().cloned().unwrap_or_default() {
                    let code = r["symbol"].as_str().and_then(symbol).unwrap_or_default();
                    let same = |x: &Rule| {
                        x.symbol == code
                            && Some(x.metric.as_str()) == r["metric"].as_str()
                            && Some(x.direction.as_str()) == r["direction"].as_str()
                            && Some(x.threshold) == r["threshold"].as_f64()
                            && (x.metric != "move"
                                || x.window_minutes.map(u64::from)
                                    == Some(r["windowMinutes"].as_u64().unwrap_or(5)))
                    };
                    if next.saved.rules.iter().any(same) {
                        continue;
                    }
                    let mut r = r.clone();
                    if let Some(o) = r.as_object_mut() {
                        o.remove("id");
                    }
                    apply_rule(&mut next, &r).map_err(|e| format!("{code} 的提醒無效：{e}"))?;
                }
                next.last_fetch = None;
                next.next_poll = 0;
            }
            "set_settings" => apply_settings(&mut next, &args)?,
            "upsert_rule" => apply_rule(&mut next, &args)?,
            // Desktop only: mcp.rs refuses it, so an agent cannot replace the user's setup.
            "import_backup" => {
                if args["format"] != BACKUP_FORMAT {
                    return Err("這不是 SmallStocks TW 的備份檔".into());
                }
                match args["version"].as_u64() {
                    Some(1) => {}
                    Some(_) => return Err("備份檔來自較新的版本，請先更新程式".into()),
                    None => return Err("備份檔缺少版本".into()),
                }
                let list = args["watchlist"].as_array().ok_or("備份檔缺少自選清單")?;
                if list.len() > 30 {
                    return Err("備份檔的自選超過 30 檔".into());
                }
                let mut codes = Vec::new();
                for s in list {
                    let c = s
                        .as_str()
                        .and_then(symbol)
                        .ok_or("備份檔裡有無效的股票代號")?;
                    if !codes.contains(&c) {
                        codes.push(c)
                    }
                }
                next.saved.watchlist = grouped(codes);
                next.saved.rules.clear();
                let rules = args["rules"].as_array().cloned().unwrap_or_default();
                if rules.len() > 100 {
                    return Err("備份檔的提醒超過 100 條".into());
                }
                for mut r in rules {
                    // A fresh id each: the old fire latch belongs to the old machine's day.
                    if let Some(o) = r.as_object_mut() {
                        o.remove("id");
                    }
                    apply_rule(&mut next, &r).map_err(|e| format!("備份檔裡的提醒無效：{e}"))?;
                }
                if let Some(v) = args.get("settings") {
                    apply_settings(&mut next, v).map_err(|e| format!("備份檔裡的設定無效：{e}"))?;
                }
                if let Some(v) = args.get("events") {
                    let mut events: Vec<Event> = serde_json::from_value(v.clone())
                        .map_err(|_| "備份檔裡的事件紀錄格式不符".to_string())?;
                    events.truncate(500);
                    next.saved.events = events;
                }
                let watched = next.saved.watchlist.clone();
                next.saved.intraday_cache.retain(|c, _| watched.contains(c));
                next.saved.local_intraday.retain(|c, _| watched.contains(c));
                next.quotes.retain(|c, _| watched.contains(c));
                next.last_fetch = None;
                next.next_poll = 0;
                next.reset_baselines();
            }
            "delete_rule" => {
                let id = args["id"].as_str().ok_or("需要規則 ID")?;
                if !next.saved.rules.iter().any(|r| r.id == id) {
                    return Err("找不到規則".into());
                };
                next.saved.rules.retain(|r| r.id != id);
            }
            _ => return Err("未知操作".into()),
        }
        next.revision += 1;
        next.config_revision += 1;
        next.persist()?;
        *self = next;
        Ok(self.snapshot())
    }
    pub fn reset_baselines(&mut self) {
        for r in &mut self.saved.rules {
            r.last_value = None;
            r.last_at = None;
            r.last_day = None;
            r.last_high = None;
            r.last_low = None;
        }
    }
    /// Applies a poll result. A failed save never discards live quotes or detected events:
    /// state stays in memory, the failure is surfaced in `error`, and saving is retried next poll.
    pub fn ingest(&mut self, quotes: Vec<Quote>, at: i64) -> Vec<Event> {
        self.ingest_market(quotes, at, "tw")
    }
    /// A US reply: keeps the session it reported and the latest five-minute line per symbol.
    pub fn ingest_us(&mut self, spark: crate::us::Spark, at: i64) -> Vec<Event> {
        if spark.session.is_some() {
            self.us_session = spark.session;
        }
        if spark.hours.is_some() {
            self.us_hours = spark.hours;
        }
        // Every symbol in the reply: its newest extended-hours price, or none.
        for q in &spark.quotes {
            self.us_extended.remove(&q.symbol);
        }
        for e in spark.extended {
            if self.saved.watchlist.contains(&e.symbol) {
                self.us_extended.insert(e.symbol.clone(), e);
            }
        }
        for s in spark.series {
            if self.saved.watchlist.contains(&s.symbol) {
                self.saved.intraday_cache.insert(s.symbol.clone(), s);
            }
        }
        self.ingest_market(spark.quotes, at, "us")
    }
    fn ingest_market(&mut self, quotes: Vec<Quote>, at: i64, market: &str) -> Vec<Event> {
        let mut next = self.clone();
        let tw_open = next.market_open(at);
        let us_open = next.us_open(at);
        let mut emitted = Vec::new();
        for q in quotes {
            if !next.saved.watchlist.contains(&q.symbol) {
                continue;
            }
            if next
                .quotes
                .get(&q.symbol)
                .is_some_and(|old| old.source_at > q.source_at)
            {
                continue;
            }
            next.record_intraday(&q, at);
            if let Some(p) = q.price {
                let list = next.recent.entry(q.symbol.clone()).or_default();
                if list.back().is_none_or(|&(t, _)| q.source_at > t) {
                    list.push_back((q.source_at, p));
                }
                while list
                    .front()
                    .is_some_and(|&(t, _)| t < q.source_at - 61 * 60_000)
                {
                    list.pop_front();
                }
            }
            let samples: Vec<(i64, f64)> = next
                .recent
                .get(&q.symbol)
                .map(|l| l.iter().copied().collect())
                .unwrap_or_default();
            for rule in next
                .saved
                .rules
                .iter_mut()
                .filter(|r| r.symbol == q.symbol && r.enabled)
            {
                let open = if q.market == "us" { us_open } else { tw_open };
                let event = if rule.metric == "move" {
                    evaluate_move(rule, &q, &samples, at, self.demo, open)
                } else {
                    evaluate(rule, &q, at, self.demo, open)
                };
                if let Some(e) = event {
                    next.saved.events.insert(0, e.clone());
                    emitted.push(e)
                }
            }
            next.quotes.insert(q.symbol.clone(), q);
        }
        next.saved.events.truncate(500);
        if market == "us" {
            next.us_last_fetch = Some(at);
            next.us_error = None;
            next.us_failures = 0;
        } else {
            next.last_fetch = Some(at);
            next.error = None;
            next.failures = 0;
        }
        if !emitted.is_empty() || at - next.last_intraday_save >= 60_000 {
            next.revision += 1;
            match next.persist() {
                Ok(()) => next.last_intraday_save = at,
                Err(e) => next.error = Some(format!("事件儲存失敗，稍後重試：{e}")),
            }
        }
        *self = next;
        emitted
    }
}

/// `open` is whether the session is open now (hours and official calendar), decided by the caller.
pub fn evaluate(r: &mut Rule, q: &Quote, at: i64, demo: bool, open: bool) -> Option<Event> {
    let fresh = q.source_at <= at + CLOCK_SLACK_MS
        && at - q.source_at <= FRESH_MS
        && q.date == exchange_day(at, q);
    if !fresh || (!demo && !open) || r.channel == "off" {
        r.last_value = None;
        r.last_at = None;
        return None;
    }
    let Some(value) = (match r.metric.as_str() {
        "price" => q.price,
        "mid" => q.mid,
        "midChangePercent" => q.mid_change_percent,
        _ => q.change_percent,
    }) else {
        r.last_value = None;
        r.last_at = None;
        return None;
    };
    if r.last_at.is_some_and(|t| q.source_at <= t) {
        return None;
    }
    let continuous = r.last_day.as_deref() == Some(&q.date)
        && r.last_at.is_some_and(|t| q.source_at - t <= FRESH_MS);
    // The day's high and low in the rule's unit. Trade-price rules only: the book mid has no such
    // record. They catch a threshold touched between two updates, which the latest price alone
    // would miss.
    let (high, low) = match r.metric.as_str() {
        "price" => (q.day_high, q.day_low),
        "changePercent" => {
            let pct = |x: Option<f64>| x.zip(q.previous).map(|(v, y)| (v / y - 1.) * 100.);
            (pct(q.day_high), pct(q.day_low))
        }
        _ => (None, None),
    };
    let touched = continuous
        && if r.direction == "above" {
            high.is_some_and(|h| h >= r.threshold) && r.last_high.is_some_and(|p| p < r.threshold)
        } else {
            low.is_some_and(|l| l <= r.threshold) && r.last_low.is_some_and(|p| p > r.threshold)
        };
    let crossed = continuous
        && r.last_value.is_some_and(|v| {
            if r.direction == "above" {
                v < r.threshold && value >= r.threshold
            } else {
                v > r.threshold && value <= r.threshold
            }
        });
    r.last_value = Some(value);
    r.last_at = Some(q.source_at);
    r.last_day = Some(q.date.clone());
    r.last_high = high;
    r.last_low = low;
    let via_touch = !crossed && touched;
    if !(crossed || via_touch)
        || r.fired_day.as_deref() == Some(&q.date)
        || r.repeat == "once" && r.fired_day.is_some()
    {
        return None;
    }
    r.fired_day = Some(q.date.clone());
    if r.repeat == "once" {
        r.enabled = false;
    }
    let metric = match r.metric.as_str() {
        "price" => "成交價",
        "mid" => "買賣中間價（委託價，非成交價）",
        "midChangePercent" => "漲跌幅（買賣中間價，非成交價）",
        _ => "漲跌幅",
    };
    let direction = if r.direction == "above" {
        "升至"
    } else {
        "降至"
    };
    let percent = !matches!(r.metric.as_str(), "price" | "mid");
    let unit = if percent {
        "" // amount() writes the percent sign
    } else if is_index(&q.symbol) {
        "點"
    } else if q.market == "us" {
        "美元"
    } else {
        "元"
    };
    let (text, value) = if via_touch {
        let (extreme, side) = if r.direction == "above" {
            (high.unwrap_or(value), "高點")
        } else {
            (low.unwrap_or(value), "低點")
        };
        (
            format!(
                "{} · {}期間內曾{} {}{}（門檻 {}；兩次更新之間的{}，非即時價）",
                label(q),
                metric,
                direction,
                amount(extreme, percent),
                unit,
                amount(r.threshold, percent),
                side
            ),
            extreme,
        )
    } else {
        (
            format!(
                "{} · {}{} {}{}（門檻 {}）",
                label(q),
                metric,
                direction,
                amount(value, percent),
                unit,
                amount(r.threshold, percent)
            ),
            value,
        )
    };
    Some(Event {
        id: uuid::Uuid::new_v4().to_string(),
        rule_id: r.id.clone(),
        symbol: q.symbol.clone(),
        text,
        source_at: q.source_at,
        detected_at: at,
        channel: r.channel.clone(),
        value,
        threshold: r.threshold,
    })
}

/// Yesterday's close of a demo symbol, and how far (percent) and when (phase) it swings around it.
/// Every symbol has its own swing, so no two demo rows move by the same percent.
pub fn demo_profile(code: &str) -> (f64, f64, f64) {
    match code {
        "t00" => (24000., 1.61, 0.),
        "o00" => (260., 1.9, 0.6),
        "2330" => (1010., 2., 0.3),
        "0050" => (60., 1.8, 0.15),
        _ => {
            let seed = code.bytes().fold(7u32, |n, b| (n * 31 + b as u32) % 997) as f64;
            (
                100. + (seed % 90.) * 10.,
                1.2 + (seed % 16.) / 10.,
                (seed % 12.) / 10.,
            )
        }
    }
}
/// Rounds a demo price to the step the symbol trades in (TWSE price steps; ETF codes start with
/// 00). Indices and US prices have two decimals.
pub fn demo_price(code: &str, price: f64) -> f64 {
    let step = if is_index(code) || is_us(code) {
        0.01
    } else if code.starts_with("00") {
        if price < 50. {
            0.01
        } else {
            0.05
        }
    } else {
        match price {
            p if p < 10. => 0.01,
            p if p < 50. => 0.05,
            p if p < 100. => 0.1,
            p if p < 500. => 0.5,
            p if p < 1000. => 1.,
            _ => 5.,
        }
    };
    ((price / step).round() * step * 100.).round() / 100.
}
pub fn demo_quotes(codes: &[String], tick: u64) -> Vec<Quote> {
    let at = now();
    codes
        .iter()
        .map(|c| {
            let (base, swing, phase) = demo_profile(c);
            let moved = (tick as f64 / 2. + phase).sin() * swing / 100.;
            let p = demo_price(c, base * (1. + moved));
            let percent = (p / base - 1.) * 100.;
            Quote {
                symbol: c.clone(),
                name: match c.as_str() {
                    "2330" => "台積電",
                    "0050" => "元大台灣50",
                    "t00" => "加權指數",
                    "o00" => "櫃買指數",
                    c => crate::us::index_name(c).unwrap_or("模擬標的"),
                }
                .into(),
                price: Some(p),
                previous: Some(base),
                bid: Some(p - 0.5),
                ask: Some(p + 0.5),
                change_percent: Some(percent),
                mid: Some(p),
                mid_change_percent: Some(percent),
                trade_at: Some(at),
                day_high: Some(p),
                day_low: Some(p),
                source_at: at,
                received_at: at,
                date: local(at).format("%Y%m%d").to_string(),
                source: "合成示範資料".into(),
                market: if is_us(c) { "us" } else { "tw" }.into(),
                utc_offset: 8 * 3600,
            }
        })
        .collect()
}

/// A rapid move: the trade price moved by `threshold` percent or more within the rule's window,
/// measured from the highest trade price in it (a drop) or the lowest (a rise). Uses only trade
/// prices this app saw itself, so it needs a full window of them first, and stocks refresh only
/// every one to two minutes; never the book mid. Fires once a day, or once.
pub fn evaluate_move(
    r: &mut Rule,
    q: &Quote,
    samples: &[(i64, f64)],
    at: i64,
    demo: bool,
    open: bool,
) -> Option<Event> {
    let fresh = q.source_at <= at + CLOCK_SLACK_MS
        && at - q.source_at <= FRESH_MS
        && q.date == exchange_day(at, q);
    if !fresh || (!demo && !open) || r.channel == "off" {
        return None;
    }
    let price = q.price?;
    if r.last_at.is_some_and(|t| q.source_at <= t) {
        return None;
    }
    r.last_at = Some(q.source_at);
    let minutes = r.window_minutes.unwrap_or(5);
    let from = q.source_at - i64::from(minutes) * 60_000;
    // History reaching back a whole window, with slack for slow stock updates: one minute, or
    // half the window when that is shorter, so a one-minute window still needs history.
    let slack = (i64::from(minutes) * 60_000 / 2).min(60_000);
    if !samples.iter().any(|&(t, _)| t <= from + slack) {
        return None;
    }
    let inside = samples
        .iter()
        .filter(|&&(t, _)| t >= from && t <= q.source_at)
        .map(|&(_, p)| p)
        .chain(std::iter::once(price));
    let drop = r.direction == "below";
    let base = if drop {
        inside.fold(f64::MIN, f64::max)
    } else {
        inside.fold(f64::MAX, f64::min)
    };
    if base <= 0. {
        return None;
    }
    let change = (price - base) / base * 100.;
    let hit = if drop {
        change <= -r.threshold
    } else {
        change >= r.threshold
    };
    if !hit
        || r.fired_day.as_deref() == Some(&q.date)
        || r.repeat == "once" && r.fired_day.is_some()
    {
        return None;
    }
    r.fired_day = Some(q.date.clone());
    if r.repeat == "once" {
        r.enabled = false;
    }
    let text = format!(
        "{} · {} 分鐘內{} {:.2}%（{:.2} → {:.2}，依本程式看到的成交價）",
        label(q),
        minutes,
        if drop { "急跌" } else { "急漲" },
        change.abs(),
        base,
        price
    );
    Some(Event {
        id: uuid::Uuid::new_v4().to_string(),
        rule_id: r.id.clone(),
        symbol: q.symbol.clone(),
        text,
        source_at: q.source_at,
        detected_at: at,
        channel: r.channel.clone(),
        value: change,
        threshold: r.threshold,
    })
}

/// What a backup file says it is; import refuses anything else.
pub const BACKUP_FORMAT: &str = "smallstocks-tw-backup";

/// set_settings: checks every field before changing it. Shared by the tool and backup import.
fn apply_settings(next: &mut Core, args: &Value) -> Result<(), String> {
    if let Some(v) = args.get("alwaysOnTop") {
        next.saved.settings.always_on_top = v.as_bool().ok_or("置頂格式錯誤")?;
    }
    if let Some(v) = args.get("rowDisplay") {
        let v = v.as_str().ok_or("列顯示格式錯誤")?;
        if !["numbers", "trend", "minimal"].contains(&v) {
            return Err("列顯示需為 numbers、trend 或 minimal".into());
        }
        next.saved.settings.row_display = v.into();
    }
    if let Some(v) = args.get("updateCheck") {
        next.saved.settings.update_check = v.as_bool().ok_or("更新檢查需為布林值")?;
    }
    if let Some(v) = args.get("opacity") {
        let v = v.as_u64().ok_or("透明度需為整數")?;
        if !(40..=100).contains(&v) {
            return Err("透明度需介於 40% 與 100%".into());
        }
        next.saved.settings.opacity = v as u8;
    }
    if let Some(v) = args.get("showCodes") {
        next.saved.settings.show_codes = v.as_bool().ok_or("代號顯示需為布林值")?;
    }
    if let Some(a) = args.get("appearance") {
        let a = a.as_str().ok_or("外觀格式錯誤")?;
        if !["small", "gray", "terminal", "txt"].contains(&a) {
            return Err("未知外觀".into());
        };
        next.saved.settings.appearance = a.into();
    }
    if let Some(p) = args.get("paused") {
        next.saved.settings.paused = p.as_bool().ok_or("暫停格式錯誤")?;
        next.reset_baselines();
    }
    if let Some(s) = args.get("refreshSeconds") {
        let s = s.as_u64().ok_or("更新秒數錯誤")?;
        if !(5..=300).contains(&s) {
            return Err("更新間隔為 5–300 秒".into());
        };
        next.saved.settings.refresh_seconds = s;
    }
    next.next_poll = 0;
    Ok(())
}

/// upsert_rule: checks the rule and adds its symbol to the watchlist. Shared by the tool and import.
fn apply_rule(next: &mut Core, args: &Value) -> Result<(), String> {
    let code = args["symbol"]
        .as_str()
        .and_then(symbol)
        .ok_or("請指定股票代號")?;
    let metric = args["metric"].as_str().ok_or("需要 metric")?;
    let dir = args["direction"].as_str().ok_or("需要 direction")?;
    let threshold = args["threshold"]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or("門檻必須是有限數字")?;
    let channel = args["channel"].as_str().unwrap_or("strip");
    let repeat = args["repeat"].as_str().unwrap_or("daily");
    if !["price", "changePercent", "mid", "midChangePercent", "move"].contains(&metric)
        || !["above", "below"].contains(&dir)
        || !["off", "log", "strip", "card"].contains(&channel)
        || !["once", "daily"].contains(&repeat)
    {
        return Err("不支援的規則欄位".into());
    }
    if matches!(metric, "price" | "mid") && threshold <= 0. {
        return Err("價格門檻必須大於零".into());
    }
    if is_us(&code) && matches!(metric, "mid" | "midChangePercent") {
        return Err("美股來源沒有買賣價，請改用成交價、漲跌幅或急漲急跌".into());
    }
    let window_minutes = if metric == "move" {
        if !(threshold > 0. && threshold <= 30.) {
            return Err("急漲急跌的幅度需介於 0 與 30%".into());
        }
        let w = match args.get("windowMinutes") {
            None | Some(Value::Null) => 5,
            Some(v) => v.as_u64().ok_or("期間需為整數分鐘")?,
        };
        if !(1..=60).contains(&w) {
            return Err("期間需為 1 到 60 分鐘".into());
        }
        Some(w as u32)
    } else {
        None
    };
    if next.saved.rules.len() >= 100 && args.get("id").is_none() {
        return Err("規則上限為 100".into());
    }
    let supplied = args
        .get("id")
        .map(|v| v.as_str().ok_or("規則 ID 格式錯誤"))
        .transpose()?;
    if let Some(id) = supplied {
        if !next.saved.rules.iter().any(|r| r.id == id) {
            return Err("找不到規則".into());
        }
    }
    if !next.saved.watchlist.contains(&code) {
        if next.saved.watchlist.len() >= 30 {
            return Err("自選清單已滿".into());
        };
        next.saved.watchlist.push(code.clone());
        next.saved.watchlist = grouped(std::mem::take(&mut next.saved.watchlist));
        next.last_fetch = None;
    }
    let id = supplied
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let enabled = args
        .get("enabled")
        .map(|v| v.as_bool().ok_or("enabled 格式錯誤"))
        .transpose()?
        .unwrap_or(true);
    // Editing preserves today's fire latch: no duplicate alert through edits/restarts.
    // A spent one-time rule that the user turns back on is a new one-time request.
    let previous = next.saved.rules.iter().find(|r| r.id == id);
    let rearmed = repeat == "once" && enabled && previous.is_some_and(|r| !r.enabled);
    let fired = previous
        .filter(|_| !rearmed)
        .and_then(|r| r.fired_day.clone());
    let rule = Rule {
        id: id.clone(),
        symbol: code,
        metric: metric.into(),
        direction: dir.into(),
        threshold,
        channel: channel.into(),
        repeat: repeat.into(),
        enabled,
        last_value: None,
        last_at: None,
        last_day: None,
        last_high: None,
        last_low: None,
        fired_day: fired,
        window_minutes,
    };
    next.saved.rules.retain(|r| r.id != id);
    next.saved.rules.push(rule);
    next.next_poll = 0;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The demo must look like a market: rows that differ, prices on the trading step, and both
    /// alerts the README pictures use reachable.
    #[test]
    fn demo_symbols_move_on_their_own() {
        let codes: Vec<String> = ["t00", "2330", "0050", "2454", "o00"]
            .iter()
            .map(|c| c.to_string())
            .collect();
        let mut lowest = [0f64; 5];
        for tick in 1..=13 {
            let quotes = demo_quotes(&codes, tick);
            // The default watchlist's three rows; other symbols may meet by chance now and then.
            let shown: std::collections::HashSet<String> = quotes[..3]
                .iter()
                .map(|q| format!("{:.2}", q.change_percent.unwrap()))
                .collect();
            assert_eq!(shown.len(), 3, "tick {tick}: {shown:?}");
            for (low, q) in lowest.iter_mut().zip(&quotes) {
                let p = q.price.unwrap();
                assert_eq!(demo_price(&q.symbol, p), p);
                *low = low.min(q.change_percent.unwrap());
            }
        }
        assert!(
            lowest[0] < -1.5,
            "TAIEX reaches the -1.5% alert: {lowest:?}"
        );
        assert!(lowest[1] < -1., "2330 falls below 1000: {lowest:?}");
        let end = intraday::demo_series("2330", Some(998.)).points;
        assert_eq!(end.last().unwrap().price, Some(998.));
    }
    #[test]
    fn an_index_alert_shows_the_name_without_the_source_code() {
        let mut index = q(Some(100.), 0);
        index.symbol = "t00".into();
        index.name = "加權指數".into();
        assert_eq!(label(&index), "加權指數");
        index.name = String::new();
        assert!(label(&index).starts_with("t00"));
        let stock = q(Some(100.), 0);
        assert_eq!(label(&stock), format!("{} {}", stock.symbol, stock.name));
        let shown = [(998., false), (59.45, false), (59.5, false), (-1.5, true)];
        assert_eq!(
            shown.map(|(v, percent)| amount(v, percent)),
            ["998", "59.45", "59.5", "-1.50%"]
        );
    }
    fn ev(r: &mut Rule, q: &Quote, at: i64, demo: bool) -> Option<Event> {
        evaluate(r, q, at, demo, trading(at))
    }
    fn q(p: Option<f64>, t: i64) -> Quote {
        Quote {
            symbol: "2330".into(),
            name: "台積電".into(),
            price: p,
            bid: Some(9999.),
            ask: None,
            previous: Some(100.),
            change_percent: p.map(|v| v - 100.),
            mid: None,
            mid_change_percent: None,
            trade_at: None,
            day_high: None,
            day_low: None,
            source_at: t,
            received_at: t,
            date: local(t).format("%Y%m%d").to_string(),
            source: "test".into(),
            market: "tw".into(),
            utc_offset: 8 * 3600,
        }
    }
    fn rule() -> Rule {
        Rule {
            id: "r1".into(),
            symbol: "2330".into(),
            metric: "price".into(),
            direction: "above".into(),
            threshold: 105.,
            channel: "strip".into(),
            repeat: "daily".into(),
            enabled: true,
            last_value: None,
            last_at: None,
            last_day: None,
            last_high: None,
            last_low: None,
            fired_day: None,
            window_minutes: None,
        }
    }
    fn ts() -> i64 {
        FixedOffset::east_opt(28800)
            .unwrap()
            .with_ymd_and_hms(2026, 11, 6, 10, 0, 0)
            .unwrap()
            .timestamp_millis()
    }
    #[test]
    fn an_index_alert_is_in_points_and_named_without_its_code() {
        let t = ts();
        let mut r = rule();
        r.symbol = "t00".into();
        let index = |p: f64, at: i64| Quote {
            symbol: "t00".into(),
            name: "加權指數".into(),
            ..q(Some(p), at)
        };
        assert!(ev(&mut r, &index(100., t), t, false).is_none());
        let e = ev(&mut r, &index(106., t + 5000), t + 5000, false).unwrap();
        assert!(
            e.text.contains("點") && !e.text.contains("元"),
            "{}",
            e.text
        );
        assert!(e.text.starts_with("加權指數"), "{}", e.text);
    }
    #[test]
    fn crossing_and_restart_latch() {
        let t = ts();
        let mut r = rule();
        assert!(ev(&mut r, &q(Some(106.), t), t, false).is_none());
        assert!(ev(&mut r, &q(Some(100.), t + 5000), t + 5000, false).is_none());
        assert!(ev(&mut r, &q(Some(106.), t + 10000), t + 10000, false).is_some());
        let saved = serde_json::to_string(&r).unwrap();
        let mut restored: Rule = serde_json::from_str(&saved).unwrap();
        ev(&mut restored, &q(Some(100.), t + 15000), t + 15000, false);
        assert!(ev(&mut restored, &q(Some(106.), t + 20000), t + 20000, false).is_none());
    }
    #[test]
    fn stale_missing_and_out_of_order_never_cross() {
        let t = ts();
        let mut r = rule();
        ev(&mut r, &q(Some(100.), t), t, false);
        assert!(ev(&mut r, &q(Some(106.), t - 5000), t, false).is_none());
        assert!(ev(&mut r, &q(Some(106.), t + 5000), t + 200000, false).is_none());
        assert!(ev(&mut r, &q(Some(106.), t + 205000), t + 205000, false).is_none());
        ev(&mut r, &q(None, t + 210000), t + 210000, false);
        assert!(ev(&mut r, &q(Some(106.), t + 215000), t + 215000, false).is_none());
    }
    #[test]
    fn day_reset_and_off_session() {
        let t = ts();
        let mut r = rule();
        ev(&mut r, &q(Some(100.), t), t, false);
        let tomorrow = t + 86400000;
        assert!(ev(&mut r, &q(Some(106.), tomorrow), tomorrow, false).is_none());
        let close = t + 4 * 3600000;
        assert!(ev(&mut r, &q(Some(110.), close), close, false).is_none());
    }
    #[test]
    fn missing_trade_not_book() {
        let t = ts();
        let v = json!({"rtcode":"0000","msgArray":[{"c":"2330","n":"台積電","d":"20261106","t":"10:00:00","z":"-","y":"100","b":"110_109_","a":"111_"}]});
        let parsed = parse_mis(&v, t).unwrap();
        assert_eq!(parsed[0].price, None);
        assert_eq!(parsed[0].bid, Some(110.));
        assert_eq!(parsed[0].change_percent, None);
    }
    #[test]
    fn symbols_and_sessions() {
        assert_eq!(symbol("0050.TW"), Some("0050".into()));
        assert!(symbol("2330&x=y").is_none());
        assert_eq!(symbol("大盤"), Some("t00".into()));
        assert!(trading(ts()));
        assert!(!trading(ts() + 86400000));
    }
    #[test]
    fn persistence_validation_and_pause_are_shared() {
        let dir = std::env::temp_dir().join(format!("smallstocks-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), true).unwrap();
        let bad = c.execute(
            "upsert_rule",
            json!({"symbol":"2330","metric":"volume","direction":"above","threshold":5}),
        );
        assert!(bad.is_err());
        assert!(c.saved.rules.is_empty());
        c.execute("upsert_rule",json!({"symbol":"2330","metric":"price","direction":"above","threshold":105,"repeat":"daily","channel":"strip"})).unwrap();
        assert!(c
            .execute("set_watchlist", json!({"symbols":["0050"]}))
            .is_err());
        let t = ts();
        c.ingest(vec![q(Some(100.), t)], t);
        let events = c.ingest(vec![q(Some(106.), t + 5000)], t + 5000);
        assert_eq!(events.len(), 1);
        let mut restored = Core::load(dir.join("state.json"), true).unwrap();
        assert_eq!(restored.saved.events.len(), 1);
        assert_eq!(
            restored.saved.rules[0].fired_day.as_deref(),
            Some("20261106")
        );
        assert!(restored.saved.rules[0].last_value.is_none());
        restored
            .execute("set_settings", json!({"paused":true}))
            .unwrap();
        assert!(restored.saved.settings.paused);
        assert!(restored
            .execute("set_settings", json!({"refreshSeconds":1}))
            .is_err());
        std::fs::remove_file(dir.join("state.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn failed_save_does_not_change_live_rules() {
        let path = std::env::temp_dir()
            .join(format!("missing-{}", uuid::Uuid::new_v4()))
            .join("state.json");
        let mut c = Core::load(path, true).unwrap();
        assert!(c
            .execute("set_watchlist", json!({"symbols":["6488"]}))
            .is_err());
        assert_eq!(c.saved.watchlist, vec!["t00", "2330", "0050"]);
    }
    #[test]
    fn failed_save_keeps_quotes_and_events_and_retries() {
        let dir = std::env::temp_dir().join(format!("smallstocks-ingest-{}", uuid::Uuid::new_v4()));
        let path = dir.join("state.json");
        // Directory does not exist yet, so every save fails.
        let mut c = Core::load(path.clone(), true).unwrap();
        c.saved.rules.push(rule());
        let t = ts();
        c.ingest(vec![q(Some(100.), t)], t);
        let events = c.ingest(vec![q(Some(106.), t + 5000)], t + 5000);
        assert_eq!(events.len(), 1, "crossing must still be reported");
        assert_eq!(c.quotes["2330"].price, Some(106.));
        assert_eq!(c.saved.events.len(), 1);
        assert!(c
            .error
            .as_deref()
            .is_some_and(|e| e.contains("事件儲存失敗")));
        // Once the folder is writable the next poll saves without losing the event.
        std::fs::create_dir_all(&dir).unwrap();
        c.ingest(vec![q(Some(107.), t + 10000)], t + 10000);
        assert_eq!(Core::load(path, true).unwrap().saved.events.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn spent_once_rule_can_be_rearmed_but_daily_latch_is_kept() {
        let dir = std::env::temp_dir().join(format!("smallstocks-once-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), true).unwrap();
        let t = ts();
        let args = |id: &str, repeat: &str, enabled: bool| json!({"id":id,"symbol":"2330","metric":"price","direction":"above","threshold":105,"repeat":repeat,"channel":"strip","enabled":enabled});
        let mut once = rule();
        once.id = "once".into();
        once.repeat = "once".into();
        let mut daily = rule();
        daily.id = "daily".into();
        c.saved.rules.extend([once, daily]);
        c.ingest(vec![q(Some(100.), t)], t);
        assert_eq!(c.ingest(vec![q(Some(106.), t + 5000)], t + 5000).len(), 2);
        assert!(
            !c.saved
                .rules
                .iter()
                .find(|r| r.id == "once")
                .unwrap()
                .enabled
        );
        c.execute("upsert_rule", args("once", "once", true))
            .unwrap();
        c.execute("upsert_rule", args("daily", "daily", true))
            .unwrap();
        let get = |c: &Core, id: &str| c.saved.rules.iter().find(|r| r.id == id).unwrap().clone();
        assert!(
            get(&c, "once").fired_day.is_none(),
            "re-enabled once rule is armed again"
        );
        assert!(
            get(&c, "daily").fired_day.is_some(),
            "daily latch survives edits"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn calendar_with(closures: &[(&str, &str)], fetched_at: i64) -> calendar::Calendar {
        calendar::Calendar {
            year: 2026,
            fetched_at,
            closures: closures
                .iter()
                .map(|(date, name)| calendar::Closure {
                    date: (*date).into(),
                    name: (*name).into(),
                })
                .collect(),
        }
    }
    #[test]
    fn official_closure_closes_a_weekday_session_and_silences_alerts() {
        let t = ts();
        let mut c = Core::load(
            std::env::temp_dir()
                .join(format!("cal-test-{}", uuid::Uuid::new_v4()))
                .join("state.json"),
            false,
        )
        .unwrap();
        // 2026-11-06 is a Friday and normally open.
        assert!(c.market_open(t));
        assert_eq!(c.closed_reason(t), None);
        c.saved.calendars.insert(
            "2026".into(),
            calendar_with(&[("2026-11-06", "測試休市日")], t),
        );
        assert!(!c.market_open(t));
        assert_eq!(c.closed_reason(t).as_deref(), Some("測試休市日"));
        // A weekend is closed without needing a reason, and other days stay open.
        assert!(!c.market_open(t + 86_400_000));
        assert_eq!(c.closed_reason(t + 86_400_000), None);
        assert!(c.market_open(t - 86_400_000));
        let mut r = rule();
        assert!(evaluate(&mut r, &q(Some(100.), t), t, false, c.market_open(t)).is_none());
        assert!(evaluate(
            &mut r,
            &q(Some(106.), t + 5000),
            t + 5000,
            false,
            c.market_open(t)
        )
        .is_none());
        let snap = c.snapshot();
        assert_eq!(snap["calendar"]["years"][0], "2026");
    }
    #[test]
    fn polling_continues_through_the_closing_auction_until_the_delayed_close_limit() {
        let c = Core::load(
            std::env::temp_dir()
                .join(format!("poll-window-{}", uuid::Uuid::new_v4()))
                .join("state.json"),
            false,
        )
        .unwrap();
        let at = |h, m, s| {
            FixedOffset::east_opt(28800)
                .unwrap()
                .with_ymd_and_hms(2026, 11, 6, h, m, s)
                .unwrap()
                .timestamp_millis()
        };
        assert!(!c.polling_window(at(8, 50, 0)));
        assert!(c.polling_window(at(8, 55, 0)));
        assert!(c.polling_window(at(13, 29, 55)));
        // The closing price is published at 13:30 and a postponed close can run to 13:33.
        assert!(c.polling_window(at(13, 30, 5)));
        assert!(c.polling_window(at(13, 35, 59)));
        assert!(!c.polling_window(at(13, 36, 0)));
        // Alerts still only run inside the session.
        assert!(!c.market_open(at(13, 30, 5)));
        assert!(c.market_open(at(13, 29, 55)));
        // A weekend is never polled.
        assert!(!c.polling_window(at(10, 0, 0) + 86_400_000));
    }
    #[test]
    fn calendar_is_fetched_when_missing_stale_or_before_open_and_retried_slowly() {
        let t = ts(); // Friday 2026-11-06 10:00 Taipei
        let mut c = Core::load(
            std::env::temp_dir()
                .join(format!("cal-due-{}", uuid::Uuid::new_v4()))
                .join("state.json"),
            false,
        )
        .unwrap();
        // November: this year and next year are both wanted, because next year's table appears late.
        assert_eq!(c.calendar_due(t), vec![2026, 2027]);
        c.calendar_errors.insert(2027, ("尚未公布".into(), t));
        assert_eq!(c.calendar_due(t + 60_000), vec![2026]);
        assert_eq!(c.calendar_due(t + 3_600_000 + 1), vec![2026, 2027]);
        c.saved.calendars.insert(
            "2026".into(),
            calendar_with(&[("2026-12-25", "行憲紀念日")], t),
        );
        assert_eq!(c.calendar_due(t + 3_600_000), vec![2027]);
        assert_eq!(c.calendar_due(t + 6 * 3_600_000), vec![2026, 2027]);
        // Weekday 08:40 the next Monday: a table fetched on Friday is refreshed once before open.
        let early = FixedOffset::east_opt(28800)
            .unwrap()
            .with_ymd_and_hms(2026, 11, 9, 8, 40, 0)
            .unwrap()
            .timestamp_millis();
        assert!(c.calendar_due(early).contains(&2026));
        c.saved.calendars.get_mut("2026").unwrap().fetched_at = early - 60_000;
        assert!(!c.calendar_due(early).contains(&2026));
    }
    #[test]
    fn last_trade_comes_from_the_trade_block_when_z_is_a_dash_and_never_from_the_book() {
        let t = ts();
        let with_trade = json!({"rtcode":"0000","msgArray":[{
            "c":"2330","n":"台積電","d":"20261106","t":"10:00:00","z":"-","y":"100","b":"99_","a":"101_",
            "trade":{"t":"09:59:41","v":12,"z":"100.5000","ft":20}}]});
        let p = parse_mis(&with_trade, t).unwrap();
        assert_eq!(p[0].price, Some(100.5), "the last trade is the price");
        assert!((p[0].change_percent.unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(p[0].mid, Some(100.), "the book mid stays a separate value");
        assert_eq!(
            p[0].trade_at,
            Some(ts() - 19_000),
            "the trade's own time is kept"
        );
        // A real z wins over the trade block.
        let both = json!({"rtcode":"0000","msgArray":[{
            "c":"2330","n":"x","d":"20261106","t":"10:00:00","z":"101.0000","y":"100",
            "trade":{"t":"09:59:41","z":"100.5000"}}]});
        assert_eq!(parse_mis(&both, t).unwrap()[0].price, Some(101.));
        // Neither z nor a usable trade block: no price, and the bid/ask is not promoted to one.
        let none = json!({"rtcode":"0000","msgArray":[{
            "c":"2330","n":"x","d":"20261106","t":"10:00:00","z":"-","y":"100","b":"99_","a":"101_","trade":null}]});
        let n = parse_mis(&none, t).unwrap();
        assert_eq!(n[0].price, None);
        assert_eq!(n[0].trade_at, None);
        let junk = json!({"rtcode":"0000","msgArray":[{
            "c":"2330","n":"x","d":"20261106","t":"10:00:00","z":"-","y":"100","trade":{"t":"09:59:41","z":"-"}}]});
        assert_eq!(parse_mis(&junk, t).unwrap()[0].price, None);
    }
    #[test]
    fn a_touch_between_two_updates_is_caught_from_the_day_high_and_low() {
        let t = ts();
        let snap = |price: f64, high: f64, low: f64, at: i64| {
            let mut x = q(Some(price), at);
            x.day_high = Some(high);
            x.day_low = Some(low);
            x
        };
        // Above 105: the day high rises through the threshold between two updates while the latest
        // price is back under it.
        let mut up = rule();
        assert!(ev(&mut up, &snap(101., 103., 99., t), t, false).is_none());
        let touched = ev(
            &mut up,
            &snap(102., 107., 99., t + 60_000),
            t + 60_000,
            false,
        )
        .expect("the high reached the threshold");
        assert!(touched.text.contains("期間內曾") && touched.text.contains("非即時價"));
        assert_eq!(touched.value, 107.);
        assert!(
            ev(
                &mut up,
                &snap(108., 108., 99., t + 120_000),
                t + 120_000,
                false
            )
            .is_none(),
            "once per day"
        );
        // Already above when first seen: nothing to report.
        let mut already = rule();
        assert!(ev(&mut already, &snap(106., 107., 99., t), t, false).is_none());
        assert!(ev(
            &mut already,
            &snap(104., 107., 99., t + 60_000),
            t + 60_000,
            false
        )
        .is_none());
        // Below 95: the day low reaches the threshold.
        let mut down = rule();
        down.direction = "below".into();
        down.threshold = 95.;
        assert!(ev(&mut down, &snap(100., 101., 97., t), t, false).is_none());
        let low = ev(
            &mut down,
            &snap(99., 101., 94., t + 60_000),
            t + 60_000,
            false,
        )
        .expect("the low reached the threshold");
        assert_eq!(low.value, 94.);
        assert!(low.text.contains("低點"));
        // A book-based rule has no day extremes and is not touched by them.
        let mut mid = rule();
        mid.metric = "mid".into();
        let mut a = snap(101., 107., 99., t);
        a.mid = Some(101.);
        let mut b = snap(102., 110., 99., t + 60_000);
        b.mid = Some(102.);
        assert!(ev(&mut mid, &a, t, false).is_none());
        assert!(ev(&mut mid, &b, t + 60_000, false).is_none());
    }
    #[test]
    fn book_mid_comes_only_from_a_sane_two_sided_book_and_is_never_a_trade() {
        let t = ts();
        let row = |b: &str, a: &str| json!({"rtcode":"0000","msgArray":[{"c":"2330","n":"台積電","d":"20261106","t":"10:00:00","z":"-","y":"100","b":b,"a":a}]});
        let p = parse_mis(&row("99_98_", "101_102_"), t).unwrap();
        assert_eq!(p[0].price, None);
        assert_eq!(p[0].mid, Some(100.));
        assert_eq!(p[0].mid_change_percent, Some(0.));
        assert_eq!(parse_mis(&row("0.0000_", "101_"), t).unwrap()[0].mid, None);
        assert_eq!(parse_mis(&row("99_", "-"), t).unwrap()[0].mid, None);
        assert_eq!(
            parse_mis(&row("102_", "101_"), t).unwrap()[0].mid,
            None,
            "a crossed book is not a price"
        );
    }
    #[test]
    fn mid_rules_cross_on_the_book_and_trade_rules_stay_silent_without_a_trade() {
        let t = ts();
        let book = |mid: f64, at: i64| {
            let mut x = q(None, at);
            x.mid = Some(mid);
            x.mid_change_percent = Some(mid - 100.);
            x
        };
        let mut mid_rule = rule();
        mid_rule.metric = "mid".into();
        let mut trade_rule = rule();
        let first = book(100., t);
        assert!(ev(&mut mid_rule, &first, t, false).is_none());
        assert!(ev(&mut trade_rule, &first, t, false).is_none());
        // Stock snapshots come about two minutes apart; that is still one continuous crossing.
        let second = book(106., t + 120_000);
        let event = ev(&mut mid_rule, &second, t + 125_000, false)
            .expect("a two-minute cadence still crosses");
        assert!(event.text.contains("買賣中間價") && event.text.contains("非成交價"));
        assert!(
            ev(&mut trade_rule, &second, t + 125_000, false).is_none(),
            "no trade price, no trade alert"
        );
    }
    #[test]
    fn rules_accept_book_metrics_and_reject_unknown_ones() {
        let dir = std::env::temp_dir().join(format!("smallstocks-mid-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), true).unwrap();
        for metric in ["mid", "midChangePercent"] {
            c.execute(
                "upsert_rule",
                json!({"symbol":"2330","metric":metric,"direction":"above","threshold":1}),
            )
            .unwrap();
        }
        assert!(c
            .execute(
                "upsert_rule",
                json!({"symbol":"2330","metric":"mid","direction":"above","threshold":0}),
            )
            .is_err());
        assert!(c
            .execute(
                "upsert_rule",
                json!({"symbol":"2330","metric":"volume","direction":"above","threshold":1}),
            )
            .is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn topmost_defaults_migrate_and_changes_persist() {
        let old: Settings = serde_json::from_value(json!({
            "appearance":"small", "paused":false, "refreshSeconds":15
        }))
        .unwrap();
        assert!(old.always_on_top);
        let dir =
            std::env::temp_dir().join(format!("smallstocks-topmost-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut core = Core::load(path.clone(), true).unwrap();
        core.execute("set_settings", json!({"alwaysOnTop":false}))
            .unwrap();
        assert!(
            !Core::load(path.clone(), true)
                .unwrap()
                .saved
                .settings
                .always_on_top
        );
        assert!(core
            .execute("set_settings", json!({"alwaysOnTop":"false"}))
            .is_err());
        assert!(!core.saved.settings.always_on_top);
        core.execute("set_settings", json!({"appearance":"terminal"}))
            .unwrap();
        assert!(!core.saved.settings.always_on_top);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn update_check_is_a_shared_persistent_setting() {
        let dir = std::env::temp_dir().join(format!("smallstocks-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut core = Core::load(path.clone(), true).unwrap();
        assert!(core.saved.settings.update_check);
        assert!(core
            .execute("set_settings", json!({"updateCheck":"no"}))
            .is_err());
        core.execute("set_settings", json!({"updateCheck":false}))
            .unwrap();
        assert!(!Core::load(path, true).unwrap().saved.settings.update_check);
        assert_eq!(core.snapshot()["settings"]["updateCheck"], false);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn old_settings_keep_numbers_by_default() {
        let cfg: Settings =
            serde_json::from_value(json!({"appearance":"gray","paused":false,"refreshSeconds":15}))
                .unwrap();
        assert_eq!(cfg.row_display, "numbers");
        assert!(!cfg.show_codes);
        assert!(cfg.update_check, "old settings keep the update check on");
        assert_eq!(cfg.appearance, "gray");
    }
    #[test]
    fn local_minutes_are_partial_and_ignore_missing_stale_future_trades() {
        let mut c = Core::load(
            std::env::temp_dir()
                .join(format!("line-test-{}", uuid::Uuid::new_v4()))
                .join("state.json"),
            false,
        )
        .unwrap();
        let t = ts();
        c.record_intraday(&q(None, t), t);
        assert!(c.saved.local_intraday.is_empty());
        c.record_intraday(&q(Some(100.), t), t);
        c.record_intraday(&q(Some(101.), t + 5000), t + 5000);
        assert_eq!(c.saved.local_intraday["2330"].points.len(), 1);
        assert_eq!(c.saved.local_intraday["2330"].points[0].price, Some(101.));
        c.record_intraday(&q(Some(102.), t + 60000), t + 60000);
        assert_eq!(c.saved.local_intraday["2330"].points.len(), 2);
        assert!(c.saved.local_intraday["2330"].partial);
        c.record_intraday(&q(Some(103.), t + 120000), t + 240000);
        c.record_intraday(&q(Some(103.), t + 600000), t);
        assert_eq!(c.saved.local_intraday["2330"].points.len(), 2);
        let monday = t + 3 * 86400000;
        c.record_intraday(&q(Some(110.), monday), monday);
        assert_eq!(c.saved.local_intraday["2330"].points.len(), 1);
    }

    #[test]
    fn backup_round_trip_and_bad_files_change_nothing() {
        let file = |name: &str| {
            let d = std::env::temp_dir().join(format!(
                "smallstocks-backup-{name}-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&d).unwrap();
            d.join("state.json")
        };
        let mut old = Core::load(file("old"), true).unwrap();
        old.execute("set_watchlist", json!({"symbols":["t00","2330","0050"]}))
            .unwrap();
        old.execute(
            "upsert_rule",
            json!({"symbol":"6488","metric":"changePercent","direction":"below",
                "threshold":-3,"channel":"card","repeat":"once"}),
        )
        .unwrap();
        old.execute(
            "upsert_rule",
            json!({"symbol":"2330","metric":"price","direction":"above","threshold":105}),
        )
        .unwrap();
        old.execute(
            "set_settings",
            json!({"rowDisplay":"trend","alwaysOnTop":false,"appearance":"terminal"}),
        )
        .unwrap();
        let t = ts();
        old.ingest(vec![q(Some(100.), t)], t);
        old.ingest(vec![q(Some(106.), t + 5000)], t + 5000);
        assert_eq!(old.saved.events.len(), 1);

        let backup = old.execute("export_backup", json!({})).unwrap();
        assert_eq!(backup["format"], BACKUP_FORMAT);
        assert!(
            backup.get("dailyCache").is_none(),
            "caches stay out of a backup"
        );
        assert!(backup["rules"][0].get("lastValue").is_none());
        assert!(backup["rules"][0].get("id").is_none());

        let mut new = Core::load(file("new"), true).unwrap();
        new.execute("import_backup", backup.clone()).unwrap();
        assert_eq!(new.saved.watchlist, old.saved.watchlist);
        let key = |c: &Core| {
            let mut v: Vec<String> = c
                .saved
                .rules
                .iter()
                .map(|r| {
                    format!(
                        "{} {} {} {} {} {} {}",
                        r.symbol,
                        r.metric,
                        r.direction,
                        r.threshold,
                        r.channel,
                        r.repeat,
                        r.enabled
                    )
                })
                .collect();
            v.sort();
            v
        };
        assert_eq!(key(&new), key(&old));
        assert_eq!(new.saved.settings.row_display, "trend");
        assert_eq!(new.saved.settings.appearance, "terminal");
        assert!(!new.saved.settings.always_on_top);
        assert_eq!(new.saved.events.len(), 1);
        let reloaded = Core::load(new.path.clone(), true).unwrap();
        assert_eq!(reloaded.saved.watchlist, old.saved.watchlist);
        assert_eq!(key(&reloaded), key(&old));

        // A wrong or damaged file is refused whole: nothing changes, nothing is saved.
        let before = serde_json::to_string(&new.saved).unwrap();
        let on_disk = std::fs::read(&new.path).unwrap();
        let with = |field: &str, value: Value| {
            let mut b = backup.clone();
            b[field] = value;
            b
        };
        let mut bad_rule = backup.clone();
        bad_rule["rules"][0]["metric"] = json!("volume");
        let mut bad_setting = backup.clone();
        bad_setting["settings"]["refreshSeconds"] = json!(1);
        let too_many: Vec<String> = (0..31).map(|i| format!("{}", 1101 + i)).collect();
        for bad in [
            json!({"format":"something-else","version":1,"watchlist":[]}),
            with("version", json!(2)),
            with("watchlist", json!(["not a code!"])),
            with("watchlist", json!(too_many)),
            with("events", json!("garbage")),
            bad_rule,
            bad_setting,
        ] {
            assert!(new.execute("import_backup", bad).is_err());
        }
        assert_eq!(serde_json::to_string(&new.saved).unwrap(), before);
        assert_eq!(std::fs::read(&new.path).unwrap(), on_disk);
    }

    #[test]
    fn rapid_move_waits_for_a_full_window_then_fires_once_a_day() {
        let m = 60_000;
        let t = ts();
        let drop = || Rule {
            metric: "move".into(),
            direction: "below".into(),
            threshold: 2.,
            window_minutes: Some(5),
            ..rule()
        };
        let seen = [
            (t, 100.),
            (t + 2 * m, 100.5),
            (t + 4 * m, 99.8),
            (t + 6 * m, 98.4),
        ];
        // Just started: less than a window of history, so nothing is judged yet.
        assert!(evaluate_move(
            &mut drop(),
            &q(Some(98.4), t + 3 * m),
            &seen[..2],
            t + 3 * m,
            true,
            true
        )
        .is_none());
        // A full window: 100.5 (the peak) to 98.4 is -2.09%, past the 2% threshold.
        let mut r = drop();
        let e = evaluate_move(
            &mut r,
            &q(Some(98.4), t + 6 * m),
            &seen,
            t + 6 * m,
            true,
            true,
        )
        .expect("a 2.09% drop within five minutes");
        assert!(e.text.contains("5 分鐘內急跌 2.09%"), "{}", e.text);
        assert!(e.text.contains("100.50 → 98.40"));
        assert!((e.value + 2.0896).abs() < 0.001);
        // Once a day.
        let more = [seen.as_slice(), &[(t + 7 * m, 97.)]].concat();
        assert!(evaluate_move(
            &mut r,
            &q(Some(97.), t + 7 * m),
            &more,
            t + 7 * m,
            true,
            true
        )
        .is_none());
        // Once ever: a once rule switches itself off.
        let mut once = Rule {
            repeat: "once".into(),
            ..drop()
        };
        assert!(evaluate_move(
            &mut once,
            &q(Some(98.4), t + 6 * m),
            &seen,
            t + 6 * m,
            true,
            true
        )
        .is_some());
        assert!(!once.enabled);
    }
    #[test]
    fn rapid_move_ignores_slow_drift_stale_and_missing_trades() {
        let m = 60_000;
        let t = ts();
        let drop = || Rule {
            metric: "move".into(),
            direction: "below".into(),
            threshold: 2.,
            window_minutes: Some(5),
            ..rule()
        };
        // -2.8% over thirty minutes, but not within any five.
        let drift = [
            (t, 100.),
            (t + 10 * m, 99.),
            (t + 20 * m, 98.),
            (t + 30 * m, 97.2),
        ];
        assert!(evaluate_move(
            &mut drop(),
            &q(Some(97.2), t + 30 * m),
            &drift,
            t + 30 * m,
            true,
            true
        )
        .is_none());
        let seen = [(t, 100.), (t + 2 * m, 100.5), (t + 6 * m, 98.4)];
        // A snapshot older than three minutes is stale.
        assert!(evaluate_move(
            &mut drop(),
            &q(Some(98.4), t + 6 * m),
            &seen,
            t + 10 * m,
            true,
            true
        )
        .is_none());
        // No trade price (only the book): no judgement.
        assert!(evaluate_move(
            &mut drop(),
            &q(None, t + 6 * m),
            &seen,
            t + 6 * m,
            true,
            true
        )
        .is_none());
        // Market closed and not demo: nothing.
        assert!(evaluate_move(
            &mut drop(),
            &q(Some(98.4), t + 6 * m),
            &seen,
            t + 6 * m,
            false,
            false
        )
        .is_none());
        // A rise rule measures from the lowest price in the window.
        let mut up = Rule {
            direction: "above".into(),
            threshold: 1.5,
            ..drop()
        };
        let rising = [(t, 100.), (t + 2 * m, 99.5), (t + 6 * m, 101.1)];
        let e = evaluate_move(
            &mut up,
            &q(Some(101.1), t + 6 * m),
            &rising,
            t + 6 * m,
            true,
            true,
        )
        .expect("+1.61% from the low");
        assert!(e.text.contains("急漲"));
    }
    #[test]
    fn rapid_move_rules_are_checked_and_run_from_live_quotes() {
        let dir = std::env::temp_dir().join(format!("smallstocks-move-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), true).unwrap();
        let rule = |extra: Value| {
            let mut a = json!({"symbol":"2330","metric":"move","direction":"below","threshold":2});
            for (k, v) in extra.as_object().unwrap() {
                a[k] = v.clone();
            }
            a
        };
        for bad in [
            json!({"threshold":0}),
            json!({"threshold":31}),
            json!({"windowMinutes":0}),
            json!({"windowMinutes":61}),
            json!({"windowMinutes":"five"}),
        ] {
            assert!(c.execute("upsert_rule", rule(bad)).is_err());
        }
        c.execute("upsert_rule", rule(json!({}))).unwrap();
        assert_eq!(
            c.saved.rules[0].window_minutes,
            Some(5),
            "five minutes by default"
        );
        c.execute(
            "upsert_rule",
            json!({"symbol":"0050","metric":"price","direction":"above","threshold":200,"windowMinutes":9}),
        )
        .unwrap();
        assert_eq!(
            c.saved.rules[1].window_minutes, None,
            "only rapid-move rules keep a window"
        );

        let m = 60_000;
        let t = ts();
        assert!(c.ingest(vec![q(Some(100.), t)], t).is_empty());
        assert!(c
            .ingest(vec![q(Some(100.5), t + 2 * m)], t + 2 * m)
            .is_empty());
        let fired = c.ingest(vec![q(Some(98.4), t + 6 * m)], t + 6 * m);
        assert_eq!(fired.len(), 1);
        assert!(fired[0].text.contains("急跌"));
        // The window survives in a backup.
        let backup = c.execute("export_backup", json!({})).unwrap();
        assert_eq!(backup["rules"][0]["windowMinutes"], 5);
    }

    #[test]
    fn opacity_is_checked_saved_and_older_files_stay_solid() {
        let dir =
            std::env::temp_dir().join(format!("smallstocks-opacity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(
            &path,
            r#"{"watchlist":["2330"],"settings":{"appearance":"small","paused":false,"refreshSeconds":15}}"#,
        )
        .unwrap();
        let mut c = Core::load(path.clone(), true).unwrap();
        assert_eq!(
            c.saved.settings.opacity, 100,
            "a settings file from before stays solid"
        );
        for bad in [json!(39), json!(101), json!("70"), json!(-5)] {
            assert!(c.execute("set_settings", json!({"opacity": bad})).is_err());
        }
        assert_eq!(c.saved.settings.opacity, 100);
        c.execute("set_settings", json!({"opacity": 70})).unwrap();
        assert_eq!(Core::load(path, true).unwrap().saved.settings.opacity, 70);
    }

    /// Replays a recorded session (the SMALLSTOCKS_CAPTURE_RAW file) through the real parse,
    /// ingest and rapid-move code, and checks every rule against a second, brute-force reading of
    /// the same rule. Not part of the normal run:
    ///   SMALLSTOCKS_REPLAY=<mis-raw.ndjson> cargo test --lib replay -- --ignored --nocapture
    #[test]
    #[ignore]
    fn replay_recorded_session_rapid_moves() {
        let Some(file) = std::env::var_os("SMALLSTOCKS_REPLAY") else {
            return;
        };
        let mut batches: Vec<(i64, Vec<Quote>)> = Vec::new();
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            let at = v["receivedAt"].as_i64().unwrap();
            let Ok(body) = serde_json::from_str::<Value>(v["body"].as_str().unwrap().trim()) else {
                continue;
            };
            if let Ok(qs) = parse_mis(&body, at) {
                batches.push((at, qs));
            }
        }
        let hm = |t: i64| local(t).format("%H:%M:%S").to_string();
        println!(
            "replayed {} responses, {} to {} (Taipei)",
            batches.len(),
            hm(batches[0].0),
            hm(batches.last().unwrap().0)
        );
        let clock = Core::load(
            std::env::temp_dir().join("smallstocks-replay-clock.json"),
            false,
        )
        .unwrap();

        // Brute force, the rule restated: every distinct trade price seen so far, recomputed whole
        // on each quote (the app keeps a pruned ring instead).
        let expect = |sym: &str, drop: bool, threshold: f64, minutes: i64| -> Option<(i64, f64)> {
            let mut seen: Vec<(i64, f64)> = Vec::new();
            let mut last_quote: Option<i64> = None;
            let mut last_eval: Option<i64> = None;
            for (at, qs) in &batches {
                let open = clock.market_open(*at);
                for q in qs.iter().filter(|q| q.symbol == sym) {
                    if last_quote.is_some_and(|t| t > q.source_at) {
                        continue;
                    }
                    last_quote = Some(q.source_at);
                    if let Some(p) = q.price {
                        if seen.last().is_none_or(|&(t, _)| q.source_at > t) {
                            seen.push((q.source_at, p));
                        }
                    }
                    let fresh = q.source_at <= at + CLOCK_SLACK_MS
                        && at - q.source_at <= FRESH_MS
                        && q.date == local(*at).format("%Y%m%d").to_string();
                    if !fresh || !open {
                        continue;
                    }
                    let Some(price) = q.price else { continue };
                    if last_eval.is_some_and(|t| q.source_at <= t) {
                        continue;
                    }
                    last_eval = Some(q.source_at);
                    let from = q.source_at - minutes * 60_000;
                    let kept = |t: i64| t >= q.source_at - 61 * 60_000;
                    let slack = (minutes * 60_000 / 2).min(60_000);
                    if !seen.iter().any(|&(t, _)| kept(t) && t <= from + slack) {
                        continue;
                    }
                    let window = seen
                        .iter()
                        .filter(|&&(t, _)| t >= from && t <= q.source_at)
                        .map(|&(_, p)| p)
                        .chain(std::iter::once(price));
                    let base = if drop {
                        window.fold(f64::MIN, f64::max)
                    } else {
                        window.fold(f64::MAX, f64::min)
                    };
                    let change = (price - base) / base * 100.;
                    if (drop && change <= -threshold) || (!drop && change >= threshold) {
                        return Some((q.source_at, change));
                    }
                }
            }
            None
        };
        // The largest move of the day per symbol and window, to set thresholds either side of it.
        let largest = |sym: &str, drop: bool, minutes: i64| -> (f64, i64) {
            let mut seen: Vec<(i64, f64)> = Vec::new();
            for (_, qs) in &batches {
                for q in qs.iter().filter(|q| q.symbol == sym) {
                    if let Some(p) = q.price {
                        if seen.last().is_none_or(|&(t, _)| q.source_at > t) {
                            seen.push((q.source_at, p));
                        }
                    }
                }
            }
            let mut best = (0., 0);
            for &(t, p) in &seen {
                let w = seen
                    .iter()
                    .filter(|&&(u, _)| u >= t - minutes * 60_000 && u <= t);
                let base = if drop {
                    w.map(|x| x.1).fold(f64::MIN, f64::max)
                } else {
                    w.map(|x| x.1).fold(f64::MAX, f64::min)
                };
                let m = ((p - base) / base * 100.).abs();
                if m > best.0 {
                    best = (m, t)
                }
            }
            best
        };

        let dir = std::env::temp_dir().join(format!("smallstocks-replay-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), false).unwrap();
        c.execute("set_watchlist", json!({"symbols":["t00","2330","0050"]}))
            .unwrap();
        let mut plan = Vec::new(); // (rule index, symbol, drop, minutes, threshold, should it be possible)
        for sym in ["t00", "2330", "0050"] {
            for minutes in [5_i64, 10] {
                for drop in [true, false] {
                    let (max, at) = largest(sym, drop, minutes);
                    println!(
                        "{sym:>4} {minutes:>2} 分鐘內最大{}: {:.3}% （{}）",
                        if drop { "跌幅" } else { "漲幅" },
                        max,
                        hm(at)
                    );
                    for (factor, label) in [(0.8, "低於最大值"), (1.2, "高於最大值")] {
                        let threshold = ((max * factor * 1000.).round() / 1000.).max(0.001);
                        c.execute(
                            "upsert_rule",
                            json!({"symbol":sym,"metric":"move","direction":if drop {"below"} else {"above"},
                                "threshold":threshold,"windowMinutes":minutes,"channel":"log","repeat":"daily"}),
                        )
                        .unwrap();
                        plan.push((
                            c.saved.rules.last().unwrap().id.clone(),
                            sym,
                            drop,
                            minutes,
                            threshold,
                            label,
                        ));
                    }
                }
            }
        }
        let mut fired: HashMap<String, (i64, f64)> = HashMap::new();
        for (at, qs) in &batches {
            for e in c.ingest(qs.clone(), *at) {
                fired
                    .entry(e.rule_id.clone())
                    .or_insert((e.source_at, e.value));
            }
        }
        println!(
            "\n{:<5}{:>4} {:<4}{:>8}  {:<10} {:<22} {:<22} 一致",
            "標的", "分鐘", "方向", "門檻%", "設定", "程式觸發", "逐筆重算"
        );
        let mut mismatches = 0;
        for (id, sym, drop, minutes, threshold, label) in &plan {
            let got = fired.get(id).copied();
            let want = expect(sym, *drop, *threshold, *minutes);
            let show = |v: Option<(i64, f64)>| {
                v.map_or("未觸發".to_string(), |(t, ch)| {
                    format!("{} ({:+.3}%)", hm(t), ch)
                })
            };
            let same = got.map(|g| g.0) == want.map(|w| w.0);
            if !same {
                mismatches += 1;
            }
            println!(
                "{:<5}{:>4} {:<4}{:>8.3}  {:<10} {:<22} {:<22} {}",
                sym,
                minutes,
                if *drop { "急跌" } else { "急漲" },
                threshold,
                label,
                show(got),
                show(want),
                if same { "是" } else { "否" }
            );
        }
        println!("events recorded: {}", c.saved.events.len());
        assert_eq!(
            mismatches, 0,
            "the app and the brute-force reading disagree"
        );
    }

    #[test]
    fn a_one_minute_window_still_needs_half_a_minute_of_history() {
        let t = ts();
        let one = || Rule {
            metric: "move".into(),
            direction: "below".into(),
            threshold: 2.,
            window_minutes: Some(1),
            ..rule()
        };
        let seen = [(t, 100.), (t + 20_000, 97.)];
        // Only 20 seconds seen: not enough for a one-minute window.
        assert!(evaluate_move(
            &mut one(),
            &q(Some(97.), t + 20_000),
            &seen,
            t + 20_000,
            true,
            true
        )
        .is_none());
        // 40 seconds seen: judged, and -3% fires.
        let later = [(t, 100.), (t + 40_000, 97.)];
        assert!(evaluate_move(
            &mut one(),
            &q(Some(97.), t + 40_000),
            &later,
            t + 40_000,
            true,
            true
        )
        .is_some());
    }

    /// After a live session (scripts/rapid-move-session.mjs): replays its raw capture with the same
    /// rapid-move rules and checks every rule fired at the same snapshot live and in the replay.
    ///   SMALLSTOCKS_REPLAY_LIVE=<session folder> cargo test --lib replay_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn replay_live_session_matches_what_fired_live() {
        let Some(dir) = std::env::var_os("SMALLSTOCKS_REPLAY_LIVE").map(PathBuf::from) else {
            return;
        };
        let live: Saved =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        let key = |r: &Rule| {
            format!(
                "{:<4} {:<5} {:>4}% {:>2} 分",
                r.symbol,
                if r.direction == "below" {
                    "急跌"
                } else {
                    "急漲"
                },
                r.threshold,
                r.window_minutes.unwrap_or(5)
            )
        };
        let moves: Vec<&Rule> = live.rules.iter().filter(|r| r.metric == "move").collect();
        // Events are kept newest first: walk them oldest first for each rule's first alert.
        let mut live_first: HashMap<String, i64> = HashMap::new();
        for e in live.events.iter().rev() {
            if let Some(r) = moves.iter().find(|r| r.id == e.rule_id) {
                live_first.entry(key(r)).or_insert(e.source_at);
            }
        }

        let tmp =
            std::env::temp_dir().join(format!("smallstocks-replay-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mut c = Core::load(tmp.join("state.json"), false).unwrap();
        c.execute("set_watchlist", json!({"symbols": live.watchlist}))
            .unwrap();
        let mut keys: HashMap<String, String> = HashMap::new();
        for r in &moves {
            c.execute(
                "upsert_rule",
                json!({"symbol":r.symbol,"metric":"move","direction":r.direction,"threshold":r.threshold,
                    "windowMinutes":r.window_minutes,"channel":"log","repeat":r.repeat}),
            )
            .unwrap();
            keys.insert(c.saved.rules.last().unwrap().id.clone(), key(r));
        }
        let raw = std::fs::read_to_string(dir.join("raw").join("mis-raw.ndjson")).unwrap();
        let mut replay_first: HashMap<String, i64> = HashMap::new();
        let mut responses = 0;
        for line in raw.lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            let at = v["receivedAt"].as_i64().unwrap();
            let Ok(body) = serde_json::from_str::<Value>(v["body"].as_str().unwrap().trim()) else {
                continue;
            };
            let Ok(qs) = parse_mis(&body, at) else {
                continue;
            };
            responses += 1;
            for e in c.ingest(qs, at) {
                replay_first
                    .entry(keys[&e.rule_id].clone())
                    .or_insert(e.source_at);
            }
        }
        let hm = |t: Option<&i64>| {
            t.map_or("未觸發".to_string(), |t| {
                local(*t).format("%H:%M:%S").to_string()
            })
        };
        println!("{responses} responses replayed; {} rules", moves.len());
        let mut all: Vec<String> = moves.iter().map(|r| key(r)).collect();
        all.sort();
        let mut differ = 0;
        for k in &all {
            let (l, r) = (live_first.get(k), replay_first.get(k));
            if l != r {
                differ += 1;
            }
            println!(
                "{k}  盤中 {:<8}  重播 {:<8}  {}",
                hm(l),
                hm(r),
                if l == r { "一致" } else { "不一致" }
            );
        }
        assert_eq!(differ, 0, "live alerts and the replay disagree");
    }

    #[test]
    fn us_tickers_are_told_apart_from_taiwan_codes() {
        for (input, want) in [
            ("aapl", Some("AAPL")),
            ("BRK.B", Some("BRK-B")),
            ("brk-b", Some("BRK-B")),
            ("QQQ", Some("QQQ")),
            ("2330", Some("2330")),
            ("00878", Some("00878")),
            ("t00", Some("t00")),
            ("2330.TW", Some("2330")),
            ("TOOLONG", None),
            ("A1", None),
            ("BRK.BBB", None),
            ("台積電", None),
            ("", None),
        ] {
            assert_eq!(symbol(input).as_deref(), want, "{input}");
        }
        assert!(is_us("AAPL") && is_us("BRK-B"));
        assert!(!is_us("2330") && !is_us("t00") && !is_us("o00"));
    }
    #[test]
    fn quick_setup_adds_symbols_and_alerts_together_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("smallstocks-setup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), false).unwrap();
        let setup = json!({
            "symbols": ["AAPL", "2454", "0050"],
            "rules": [
                {"symbol":"2454","metric":"price","direction":"below","threshold":1500,"repeat":"daily","channel":"strip"},
                {"symbol":"0050","metric":"move","direction":"below","threshold":1,"windowMinutes":5,"repeat":"daily","channel":"strip"}
            ]
        });
        c.execute("add_setup", setup.clone()).unwrap();
        assert_eq!(
            c.saved.watchlist,
            vec!["t00", "2330", "0050", "2454", "AAPL"]
        );
        assert_eq!(c.saved.rules.len(), 2);
        // The same setup pasted twice adds nothing new.
        c.execute("add_setup", setup).unwrap();
        assert_eq!(c.saved.rules.len(), 2);
        // One bad alert: nothing of that paste is kept.
        let bad = json!({
            "symbols": ["6488"],
            "rules": [{"symbol":"AAPL","metric":"mid","direction":"above","threshold":1,"repeat":"daily","channel":"strip"}]
        });
        assert!(c.execute("add_setup", bad).is_err());
        assert!(!c.saved.watchlist.contains(&"6488".to_string()));
        // More than 30 in all is refused with the count.
        let many: Vec<String> = (1101..1130).map(|n| n.to_string()).collect();
        let err = c
            .execute("add_setup", json!({"symbols": many}))
            .unwrap_err();
        assert!(err.contains("30"), "{err}");
    }
    #[test]
    fn watchlist_keeps_taiwan_first_then_us_in_the_users_order() {
        let dir = std::env::temp_dir().join(format!("smallstocks-group-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), false).unwrap();
        c.execute(
            "set_watchlist",
            json!({"symbols":["TSM","2330","AAPL","t00"]}),
        )
        .unwrap();
        assert_eq!(c.saved.watchlist, vec!["2330", "t00", "TSM", "AAPL"]);
        // A rule on a new Taiwan code adds it before the US rows, not at the end.
        c.execute(
            "upsert_rule",
            json!({"symbol":"0050","metric":"price","direction":"above","threshold":200,
                   "repeat":"daily","channel":"log"}),
        )
        .unwrap();
        assert_eq!(
            c.saved.watchlist,
            vec!["2330", "t00", "0050", "TSM", "AAPL"]
        );
        // A list saved mixed by an older version is grouped when loaded.
        std::fs::write(
            dir.join("state.json"),
            serde_json::to_vec(&json!({"watchlist":["AAPL","2330"]})).unwrap(),
        )
        .unwrap();
        let reloaded = Core::load(dir.join("state.json"), false).unwrap();
        assert_eq!(reloaded.saved.watchlist, vec!["2330", "AAPL"]);
    }
    #[test]
    fn us_quotes_use_new_york_days_and_the_us_session() {
        let dir = std::env::temp_dir().join(format!("smallstocks-us-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Core::load(dir.join("state.json"), false).unwrap();
        c.execute("set_watchlist", json!({"symbols":["AAPL","2330"]}))
            .unwrap();
        // The book mid does not exist for US quotes.
        assert!(c
            .execute(
                "upsert_rule",
                json!({"symbol":"AAPL","metric":"mid","direction":"above","threshold":200})
            )
            .is_err());
        c.execute(
            "upsert_rule",
            json!({"symbol":"AAPL","metric":"price","direction":"above","threshold":200,"channel":"log"}),
        )
        .unwrap();
        // Wednesday 2026-11-11 10:00 New York (EST, UTC-5) = 23:00 Taipei: a Taipei evening.
        let open_at = Utc
            .with_ymd_and_hms(2026, 11, 11, 15, 0, 0)
            .unwrap()
            .timestamp_millis();
        let session = crate::us::Session {
            start: open_at - 30 * 60_000,
            end: open_at + 6 * 3_600_000,
            offset: -5 * 3600,
        };
        let us = |price: f64, at: i64| Quote {
            symbol: "AAPL".into(),
            name: "Apple Inc.".into(),
            price: Some(price),
            bid: None,
            ask: None,
            previous: Some(190.),
            change_percent: Some((price / 190. - 1.) * 100.),
            mid: None,
            mid_change_percent: None,
            trade_at: Some(at),
            day_high: Some(price),
            day_low: Some(price),
            source_at: at,
            received_at: at,
            date: "20261111".into(),
            source: crate::us::SOURCE.into(),
            market: "us".into(),
            utc_offset: -5 * 3600,
        };
        let spark = |price: f64, at: i64| crate::us::Spark {
            quotes: vec![us(price, at)],
            session: Some(session),
            series: vec![],
            extended: vec![],
            hours: None,
        };
        // Before the first US reply the session is unknown: closed, nothing is judged.
        assert!(!c.us_open(open_at));
        assert!(c.ingest_us(spark(199., open_at), open_at).is_empty());
        assert!(c.us_open(open_at), "the reply told the session");
        assert_eq!(c.us_last_fetch, Some(open_at));
        assert_eq!(c.last_fetch, None, "the Taiwan side is untouched");
        // Taipei is already on the 12th after midnight, New York still on the 11th: still fresh.
        let late = Utc
            .with_ymd_and_hms(2026, 11, 11, 16, 30, 0)
            .unwrap()
            .timestamp_millis();
        assert!(c
            .ingest_us(spark(199.5, late - 60_000), late - 60_000)
            .is_empty());
        let fired = c.ingest_us(spark(201., late), late);
        assert_eq!(fired.len(), 1, "a crossing in the US session fires");
        assert!(fired[0].text.contains("美元"), "{}", fired[0].text);
        // After the session: no judging.
        let mut after = c.clone();
        after.saved.rules[0].fired_day = None;
        let closed = session.end + 60_000;
        assert!(after
            .ingest_us(spark(180., closed - 30_000), closed)
            .is_empty());
        assert!(!after.us_open(closed));
        // A US failure is the US side's own error.
        assert!(c.error.is_none());
    }

    #[test]
    fn a_computer_clock_ten_seconds_slow_still_monitors() {
        let t = ts();
        let mut r = rule();
        // Baseline, then a crossing whose source time is ten seconds ahead of this clock.
        assert!(ev(&mut r, &q(Some(100.), t + 10_000), t, false).is_none());
        assert!(ev(&mut r, &q(Some(106.), t + 70_000), t + 60_000, false).is_some());
        // Two minutes ahead is not a slow clock: refused.
        let mut far = rule();
        assert!(ev(&mut far, &q(Some(100.), t + 120_000), t, false).is_none());
        assert!(far.last_value.is_none());
    }
    #[test]
    fn every_us_request_is_a_new_url() {
        let a = crate::us::spark_url(&["AAPL".into()]);
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = crate::us::spark_url(&["AAPL".into()]);
        assert_ne!(a, b, "a repeated URL is served from a five-minute cache");
        assert!(a.contains("symbols=AAPL") && a.contains("_="));
    }
}
