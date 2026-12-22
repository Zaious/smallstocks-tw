//! US quotes from Yahoo Finance's public spark endpoint: no key, no login, one request for every
//! US symbol on the watchlist. It is an unofficial endpoint (Yahoo offers no official API), so the
//! app labels it as such; it may change or stop without notice.
//!
//! The response also carries the exchange's current trading period (start and end of the regular
//! session, with the UTC offset), so New York daylight saving and US holidays come from the source
//! instead of a calendar kept here.
use crate::core::Quote;
use crate::intraday::{Point, Series};
use serde_json::Value;

pub const SOURCE: &str = "Yahoo Finance（非官方）";

/// One entry of the shared Chinese-name list (src/us-names.json); the first name is shown.
pub struct Named {
    pub symbol: String,
    pub names: Vec<String>,
}
struct Names {
    indices: Vec<Named>,
    stocks: Vec<Named>,
}
fn names() -> &'static Names {
    static NAMES: std::sync::OnceLock<Names> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../src/us-names.json"))
            .expect("us-names.json is valid JSON");
        let list = |key: &str| -> Vec<Named> {
            v[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    Some(Named {
                        symbol: e["symbol"].as_str()?.to_owned(),
                        names: e["names"]
                            .as_array()?
                            .iter()
                            .filter_map(|n| n.as_str().map(str::to_owned))
                            .collect(),
                    })
                })
                .filter(|n| !n.names.is_empty())
                .collect()
        };
        Names {
            indices: list("indices"),
            stocks: list("stocks"),
        }
    })
}
/// The US indices the app follows (^SOX, ^IXIC, ^GSPC, ^DJI); Yahoo has many more, not offered.
pub fn is_index(code: &str) -> bool {
    names().indices.iter().any(|n| n.symbol == code)
}
/// The Chinese name of a US index (費城半導體 for ^SOX).
pub fn index_name(code: &str) -> Option<&'static str> {
    names()
        .indices
        .iter()
        .find(|n| n.symbol == code)
        .map(|n| n.names[0].as_str())
}
/// A US index typed by one of its names (費半, 那斯達克) or its code without the caret.
pub fn index_alias(text: &str) -> Option<String> {
    let t = text.trim();
    names()
        .indices
        .iter()
        .find(|n| {
            n.names.iter().any(|a| a.eq_ignore_ascii_case(t)) || n.symbol.eq_ignore_ascii_case(t)
        })
        .map(|n| n.symbol.clone())
}
/// Symbols whose Chinese name contains the query, the closest first: an exact name, then a name
/// that starts with it, then one that contains it. Yahoo's search finds nothing for Chinese text.
pub fn search_names(query: &str) -> Vec<(String, String)> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, String, String)> = names()
        .indices
        .iter()
        .chain(&names().stocks)
        .filter_map(|n| {
            // An index by its code, with or without the caret (SOX, ^SOX).
            if n.symbol.starts_with('^')
                && n.symbol
                    .trim_start_matches('^')
                    .eq_ignore_ascii_case(q.trim_start_matches('^'))
            {
                return Some((0, n.symbol.clone(), n.names[0].clone()));
            }
            let rank = n
                .names
                .iter()
                .filter_map(|a| {
                    if a.eq_ignore_ascii_case(q) {
                        Some((0, a))
                    } else if a.starts_with(q) {
                        Some((1, a))
                    } else if a.contains(q) {
                        Some((2, a))
                    } else {
                        None
                    }
                })
                .min_by_key(|(r, _)| *r)?;
            // An exact alias is shown as typed (台積ADR), so a pasted name matches it exactly.
            let shown = if rank.0 == 0 { rank.1 } else { &n.names[0] };
            Some((rank.0, n.symbol.clone(), shown.clone()))
        })
        .collect();
    hits.sort_by_key(|(r, _, _)| *r);
    hits.into_iter().map(|(_, s, n)| (s, n)).collect()
}

/// The regular session the source reported: start and end (ms) and the exchange's UTC offset (s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Session {
    pub start: i64,
    pub end: i64,
    pub offset: i32,
}

pub struct Spark {
    pub quotes: Vec<Quote>,
    pub session: Option<Session>,
    /// The latest session's five-minute closes per symbol, for the single-row trend.
    pub series: Vec<Series>,
    /// Pre-market or after-hours prices, for display only (never a quote, never an alert).
    pub extended: Vec<Extended>,
    /// Start of pre-market and end of after-hours around the reported session (ms).
    pub hours: Option<(i64, i64)>,
}

/// A trade outside the regular session (pre-market 04:00-09:30, after-hours 16:00-20:00 New
/// York), compared with the last regular close. Shown only, and only until its window ends.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extended {
    pub symbol: String,
    /// "pre" or "post".
    pub session: String,
    pub price: f64,
    /// Source time of that trade (ms).
    pub at: i64,
    /// The regular-session close it is compared with.
    pub base: f64,
    pub change_percent: f64,
    /// When its window ends (ms); after that it is no longer shown.
    pub until: i64,
}

pub fn spark_url(codes: &[String]) -> String {
    let mut url = reqwest::Url::parse("https://query1.finance.yahoo.com/v7/finance/spark").unwrap();
    url.query_pairs_mut()
        .append_pair("symbols", &codes.join(","))
        .append_pair("range", "1d")
        .append_pair("interval", "5m")
        // Pre-market and after-hours points too, shown apart from the regular quote.
        .append_pair("includePrePost", "true")
        // The reply may be cached for five minutes (max-age=300): without a fresh URL the app
        // was handed the same snapshot for five minutes at a time. Same trick as the MIS URL.
        .append_pair("_", &crate::core::now().to_string());
    url.into()
}

pub fn search_url(query: &str) -> String {
    let mut url =
        reqwest::Url::parse("https://query2.finance.yahoo.com/v1/finance/search").unwrap();
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("quotesCount", "8")
        .append_pair("newsCount", "0");
    url.into()
}

/// US listings in a search reply: stocks and ETFs on NYSE, Nasdaq and the other US venues.
pub fn parse_search(v: &Value) -> Vec<(String, String)> {
    const US: [&str; 9] = [
        "NMS", "NYQ", "NGM", "NCM", "ASE", "PCX", "BTS", "NAS", "NYS",
    ];
    v["quotes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|q| {
            matches!(q["quoteType"].as_str(), Some("EQUITY") | Some("ETF"))
                && q["exchange"].as_str().is_some_and(|e| US.contains(&e))
        })
        .filter_map(|q| {
            let code = crate::core::symbol(q["symbol"].as_str()?)?;
            crate::core::is_us(&code).then(|| {
                let name = q["shortname"]
                    .as_str()
                    .or(q["longname"].as_str())
                    .unwrap_or(&code)
                    .trim()
                    .to_string();
                (code, name)
            })
        })
        .collect()
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite() && *n > 0.)
}

/// Daily bars of one month (`YYYY-MM`), padded by a day on each side for time zones; `parse_daily`
/// keeps the month's own New York dates.
pub fn daily_url(code: &str, month: &str) -> Option<String> {
    use chrono::{Datelike, NaiveDate};
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
    let next = if first.month() == 12 {
        NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)?
    } else {
        NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)?
    };
    let secs = |d: NaiveDate| d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp());
    let mut url = reqwest::Url::parse(&format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{code}"
    ))
    .ok()?;
    url.query_pairs_mut()
        .append_pair("period1", &(secs(first)? - 86_400).to_string())
        .append_pair("period2", &(secs(next)? + 86_400).to_string())
        .append_pair("interval", "1d");
    Some(url.into())
}

/// One month of daily bars from Yahoo's chart reply. A bar for a session that has not ended yet
/// is left out (it is still moving), as is any bar with a missing or inconsistent price. Prices
/// are as Yahoo gives them: adjusted for splits, not for dividends.
pub fn parse_daily(
    v: &Value,
    code: &str,
    month: &str,
    at: i64,
) -> Result<crate::daily::Series, String> {
    let r = &v["chart"]["result"][0];
    if r.is_null() {
        return Err(v["chart"]["error"]["description"]
            .as_str()
            .map(|e| format!("美股日線無法讀取：{e}"))
            .unwrap_or_else(|| "美股日線格式不符".into()));
    }
    let meta = &r["meta"];
    let offset = meta["gmtoffset"].as_i64().unwrap_or(-5 * 3600) as i32;
    let regular = &meta["currentTradingPeriod"]["regular"];
    // The session that is running or next: its bar is not final until it ends.
    let unfinished = regular["start"]
        .as_i64()
        .zip(regular["end"].as_i64())
        .filter(|(_, end)| at < end * 1000)
        .map(|(start, _)| exchange_day(start * 1000, offset));
    let stamps = r["timestamp"].as_array().ok_or("美股日線缺日期")?;
    let q = &r["indicators"]["quote"][0];
    let col = |name: &str, i: usize| num(&q[name][i]);
    let mut previous = num(&meta["chartPreviousClose"]);
    let mut days = Vec::new();
    for (i, t) in stamps.iter().enumerate() {
        let Some(ms) = t.as_i64().and_then(|t| t.checked_mul(1000)) else {
            continue;
        };
        let day = exchange_day(ms, offset);
        let (Some(open), Some(high), Some(low), Some(close)) = (
            col("open", i),
            col("high", i),
            col("low", i),
            col("close", i),
        ) else {
            continue;
        };
        if Some(&day) == unfinished.as_ref() || ms > at {
            continue;
        }
        let in_month = format!("{}-{}", &day[..4], &day[4..6]) == month;
        if !in_month {
            // A padding day before the month still gives the first day its change.
            if day.as_str() < format!("{}01", month.replace('-', "")).as_str() {
                previous = Some(close);
            }
            continue;
        }
        if low > high || close < low || close > high || open < low || open > high {
            continue;
        }
        let change = previous.map(|p| close - p);
        days.push(crate::daily::Day {
            date: format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..]),
            open,
            high,
            low,
            close,
            change,
            change_percent: previous.map(|p| (close / p - 1.) * 100.),
            volume: q["volume"][i]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.),
            volume_unit: "股".into(),
        });
        previous = Some(close);
    }
    days.dedup_by(|a, b| a.date == b.date);
    Ok(crate::daily::Series {
        symbol: code.into(),
        month: month.into(),
        source: SOURCE.into(),
        fetched_at: at,
        days,
    })
}

pub fn fetch_daily(
    client: &reqwest::blocking::Client,
    code: &str,
    month: &str,
) -> Result<crate::daily::Series, String> {
    let url = daily_url(code, month).ok_or("無效的月份")?;
    let v: Value = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("美股日線無法讀取：{e}"))?;
    parse_daily(&v, code, month, crate::core::now())
}

fn exchange_day(ms: i64, offset: i32) -> String {
    use chrono::TimeZone;
    chrono::FixedOffset::east_opt(offset)
        .unwrap_or_else(|| chrono::FixedOffset::west_opt(5 * 3600).unwrap())
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%Y%m%d").to_string())
        .unwrap_or_default()
}

pub fn parse_spark(v: &Value, received: i64) -> Result<Spark, String> {
    let results = v["spark"]["result"].as_array().ok_or("美股報價格式不符")?;
    let mut quotes = Vec::new();
    let mut series = Vec::new();
    let mut session = None;
    let mut extended = Vec::new();
    let mut hours = None;
    for r in results {
        let Some(code) = r["symbol"]
            .as_str()
            .and_then(crate::core::symbol)
            .filter(|c| crate::core::is_us(c))
        else {
            continue;
        };
        let resp = &r["response"][0];
        let meta = &resp["meta"];
        let regular = &meta["currentTradingPeriod"]["regular"];
        let offset = regular["gmtoffset"]
            .as_i64()
            .or(meta["gmtoffset"].as_i64())
            .unwrap_or(-5 * 3600) as i32;
        let window = |name: &str| {
            let p = &meta["currentTradingPeriod"][name];
            p["start"]
                .as_i64()
                .zip(p["end"].as_i64())
                .map(|(s, e)| (s * 1000, e * 1000))
        };
        let (pre, post) = (window("pre"), window("post"));
        if hours.is_none() {
            hours = pre.zip(post).map(|((s, _), (_, e))| (s, e));
        }
        let outside = |t: i64| {
            [pre, post]
                .iter()
                .flatten()
                .any(|(s, e)| (*s..*e).contains(&t))
        };
        if session.is_none() {
            if let (Some(s), Some(e)) = (regular["start"].as_i64(), regular["end"].as_i64()) {
                session = Some(Session {
                    start: s * 1000,
                    end: e * 1000,
                    offset,
                });
            }
        }
        let (Some(price), Some(at)) = (
            num(&meta["regularMarketPrice"]),
            meta["regularMarketTime"].as_i64().map(|t| t * 1000),
        ) else {
            continue;
        };
        let previous = num(&meta["previousClose"]).or(num(&meta["chartPreviousClose"]));
        // An index is shown by its Chinese name (費城半導體, not "PHLX Semiconductor").
        let name = index_name(&code)
            .or(meta["shortName"].as_str())
            .or(meta["longName"].as_str())
            .unwrap_or(&code)
            .trim()
            .to_string();
        quotes.push(Quote {
            symbol: code.clone(),
            name,
            price: Some(price),
            bid: None,
            ask: None,
            previous,
            change_percent: previous.map(|p| (price / p - 1.) * 100.),
            mid: None,
            mid_change_percent: None,
            trade_at: Some(at),
            day_high: num(&meta["regularMarketDayHigh"]),
            day_low: num(&meta["regularMarketDayLow"]),
            source_at: at,
            received_at: received,
            date: exchange_day(at, offset),
            source: SOURCE.into(),
            market: "us".into(),
            utc_offset: offset,
        });
        let stamps = resp["timestamp"].as_array();
        let closes = resp["indicators"]["quote"][0]["close"].as_array();
        if let (Some(stamps), Some(closes)) = (stamps, closes) {
            let points: Vec<Point> = stamps
                .iter()
                .zip(closes)
                .filter_map(|(t, p)| {
                    Some(Point {
                        at: t.as_i64()?.checked_mul(1000)?,
                        price: num(p),
                    })
                })
                .filter(|p| p.at <= received + crate::core::CLOCK_SLACK_MS)
                .collect();
            // The latest trade outside the regular session, newer than the regular close.
            let last_out = points
                .iter()
                .rev()
                .find(|p| p.price.is_some() && outside(p.at) && p.at > at);
            if let Some(p) = last_out {
                let (side, until) = match (pre, post) {
                    (Some((s, e)), _) if (s..e).contains(&p.at) => ("pre", e),
                    (_, Some((_, e))) => ("post", e),
                    _ => ("pre", p.at),
                };
                let ext = p.price.unwrap();
                extended.push(Extended {
                    symbol: code.clone(),
                    session: side.into(),
                    price: ext,
                    at: p.at,
                    base: price,
                    change_percent: (ext / price - 1.) * 100.,
                    until,
                });
            }
            // The trend line is the regular session only.
            let points: Vec<Point> = points.into_iter().filter(|p| !outside(p.at)).collect();
            if points.iter().filter(|p| p.price.is_some()).count() >= 2 {
                series.push(Series {
                    symbol: code.clone(),
                    date: exchange_day(at, offset),
                    source: "Yahoo Finance · 5 分鐘取樣（非官方）".into(),
                    fetched_at: received,
                    partial: false,
                    points,
                });
            }
        }
    }
    Ok(Spark {
        quotes,
        session,
        series,
        extended,
        hours,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(symbol: &str, price: f64, at_s: i64) -> Value {
        json!({"symbol":symbol,"currency":"USD","regularMarketPrice":price,"regularMarketTime":at_s,
            "previousClose":100.0,"chartPreviousClose":99.0,"regularMarketDayHigh":price+1.,
            "regularMarketDayLow":price-1.,"shortName":"Apple Inc.","gmtoffset":-18000,
            "currentTradingPeriod":{"regular":{"start":1794839400,"end":1794862800,"gmtoffset":-18000}}})
    }

    #[test]
    fn spark_gives_quotes_session_and_trend() {
        // 2026-11-13 16:00 New York = 2026-11-14 05:00 Taipei: the US date stays the 13th.
        let at = 1794603600;
        let v = json!({"spark":{"result":[
            {"symbol":"AAPL","response":[{"meta":meta("AAPL",102.,at),
                "timestamp":[at-600,at-300,at],"indicators":{"quote":[{"close":[101.,null,102.]}]}}]},
            {"symbol":"BRK-B","response":[{"meta":meta("BRK-B",590.,at),"timestamp":[],"indicators":{"quote":[{"close":[]}]}}]},
            {"symbol":"2330","response":[{"meta":meta("2330",1.,at)}]}
        ]}});
        let s = parse_spark(&v, at * 1000 + 1000).unwrap();
        let aapl = &s.quotes[0];
        assert_eq!(aapl.symbol, "AAPL");
        assert_eq!(aapl.market, "us");
        assert_eq!(aapl.date, "20261113");
        assert_eq!(aapl.source_at, at * 1000);
        assert!(
            (aapl.change_percent.unwrap() - 2.).abs() < 1e-9,
            "from previousClose"
        );
        assert!(
            aapl.mid.is_none() && aapl.bid.is_none(),
            "no book from this source"
        );
        assert_eq!(s.quotes[1].symbol, "BRK-B");
        assert_eq!(
            s.quotes.len(),
            2,
            "a Taiwan code in a US reply is not a US quote"
        );
        assert_eq!(
            s.session,
            Some(Session {
                start: 1794839400000,
                end: 1794862800000,
                offset: -18000
            })
        );
        assert_eq!(s.series.len(), 1, "two prices needed for a line");
        assert_eq!(s.series[0].points.len(), 3);
    }

    #[test]
    fn chinese_names_find_us_symbols_and_the_four_indices() {
        use crate::core::{is_index, is_us, symbol};
        assert_eq!(search_names("輝達")[0], ("NVDA".into(), "輝達".into()));
        assert_eq!(search_names("台積ADR")[0], ("TSM".into(), "台積ADR".into()));
        // Exact first, then names that only contain the query.
        let fei: Vec<String> = search_names("費半").into_iter().map(|(c, _)| c).collect();
        assert_eq!(fei[0], "^SOX");
        assert!(fei.contains(&"SOXX".to_string()) && fei.contains(&"SOXL".to_string()));
        assert_eq!(search_names("sox")[0], ("^SOX".into(), "費城半導體".into()));
        assert!(
            search_names("台達電").is_empty(),
            "a Taiwan name is not a US one"
        );
        assert_eq!(symbol("費半"), Some("^SOX".into()));
        assert_eq!(symbol("那斯達克"), Some("^IXIC".into()));
        assert_eq!(symbol("^gspc"), Some("^GSPC".into()));
        assert_eq!(symbol("^VIX"), None, "only the listed indices");
        assert!(is_us("^DJI") && is_index("^DJI") && !is_index("AAPL"));
        assert_eq!(index_name("^SOX"), Some("費城半導體"));
    }

    #[test]
    fn daily_bars_keep_their_month_and_wait_for_the_session_to_end() {
        // Bars stamped 09:30 New York (14:30 UTC): Fri 2026-10-30, Mon 11-02, Tue 11-03, and
        // Wed 11-04 whose session (14:30-21:00 UTC) is still running at `at`.
        let bar = |d: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, if d > 20 { 10 } else { 11 }, d)
                .unwrap()
                .and_hms_opt(14, 30, 0)
                .unwrap()
                .and_utc()
                .timestamp()
        };
        let wed = bar(4);
        let at = (wed + 3 * 3600) * 1000;
        let v = json!({"chart":{"result":[{
            "meta":{"gmtoffset":-18000,"chartPreviousClose":90.0,
                "currentTradingPeriod":{"regular":{"start":wed,"end":wed+23400,"gmtoffset":-18000}}},
            "timestamp":[bar(30),bar(2),bar(3),wed],
            "indicators":{"quote":[{
                "open":[99.,100.,101.,103.],"high":[101.,102.,104.,105.],"low":[98.,99.,100.,102.],
                "close":[100.,101.,103.,104.],"volume":[5,6,7,8]}]}}],"error":null}});
        let s = parse_daily(&v, "AAPL", "2026-11", at).unwrap();
        let dates: Vec<&str> = s.days.iter().map(|d| d.date.as_str()).collect();
        assert_eq!(
            dates,
            ["2026-11-02", "2026-11-03"],
            "October and the running session left out"
        );
        assert!(
            (s.days[0].change_percent.unwrap() - 1.).abs() < 1e-9,
            "from the October close"
        );
        assert_eq!(s.days[1].volume, Some(7.));
        assert_eq!(s.days[1].volume_unit, "股");
        assert_eq!(s.source, SOURCE);
        // After the session ends, Wednesday counts.
        let later = parse_daily(&v, "AAPL", "2026-11", (wed + 23400 + 60) * 1000).unwrap();
        assert_eq!(later.days.len(), 3);
        assert!(parse_daily(
            &json!({"chart":{"result":null,"error":{"description":"No data found"}}}),
            "AAPL",
            "2026-11",
            at
        )
        .unwrap_err()
        .contains("No data found"));
        let url = daily_url("^SOX", "2026-12").unwrap();
        assert!(
            url.contains("chart/%5ESOX") || url.contains("chart/^SOX"),
            "{url}"
        );
        assert!(url.contains("interval=1d"));
    }

    #[test]
    fn pre_market_trades_are_shown_apart_and_kept_out_of_the_line() {
        // A close at 342.01 (21:00 UTC), then the next pre-market (09:00-14:30 UTC) trades at 344.
        let close = 1797800400; // 2026-12-20 21:00 UTC
        let pre = 1797843600; // 2026-12-21 09:00 UTC
        let mut m = meta("AAPL", 342.01, close);
        m["currentTradingPeriod"] = json!({
            "pre":{"start":pre,"end":pre+19800},
            "regular":{"start":pre+19800,"end":pre+43200,"gmtoffset":-18000},
            "post":{"start":pre+43200,"end":pre+57600}});
        let v = json!({"spark":{"result":[{"symbol":"AAPL","response":[{"meta":m,
            "timestamp":[pre+60,pre+600,pre+3000],
            "indicators":{"quote":[{"close":[343.,null,344.]}]}}]}]}});
        let s = parse_spark(&v, (pre + 3060) * 1000).unwrap();
        assert_eq!(
            s.quotes[0].price,
            Some(342.01),
            "the quote stays the regular close"
        );
        assert_eq!(s.quotes[0].source_at, close * 1000);
        let e = &s.extended[0];
        assert_eq!(
            (e.session.as_str(), e.price, e.at),
            ("pre", 344., (pre + 3000) * 1000)
        );
        assert!((e.change_percent - (344. / 342.01 - 1.) * 100.).abs() < 1e-9);
        assert_eq!(e.until, (pre + 19800) * 1000);
        assert!(
            s.series.is_empty(),
            "pre-market points are not the session line"
        );
        assert_eq!(s.hours, Some((pre * 1000, (pre + 57600) * 1000)));
        // After-hours: a trade after the regular close of the same day.
        let today_close = pre + 43200;
        let mut m = meta("AAPL", 345., today_close);
        m["currentTradingPeriod"] = json!({
            "pre":{"start":pre,"end":pre+19800},
            "regular":{"start":pre+19800,"end":today_close,"gmtoffset":-18000},
            "post":{"start":today_close,"end":pre+57600}});
        let v = json!({"spark":{"result":[{"symbol":"AAPL","response":[{"meta":m,
            "timestamp":[today_close-600,today_close-300,today_close+600],
            "indicators":{"quote":[{"close":[344.,345.,346.]}]}}]}]}});
        let s = parse_spark(&v, (today_close + 700) * 1000).unwrap();
        assert_eq!(s.extended[0].session, "post");
        assert_eq!(
            s.series[0].points.len(),
            2,
            "after-hours left out of the line"
        );
        // No trade outside the session: nothing extended.
        let v = json!({"spark":{"result":[{"symbol":"AAPL","response":[{"meta":meta("AAPL",1.,close)}]}]}});
        assert!(parse_spark(&v, close * 1000).unwrap().extended.is_empty());
    }

    #[test]
    fn an_index_is_named_in_chinese() {
        let at = 1794603600;
        let v = json!({"spark":{"result":[
            {"symbol":"^SOX","response":[{"meta":meta("^SOX",7000.,at)}]}
        ]}});
        let s = parse_spark(&v, at * 1000).unwrap();
        assert_eq!(s.quotes[0].name, "費城半導體");
    }

    #[test]
    fn search_keeps_us_stocks_and_etfs_only() {
        let v = json!({"quotes":[
            {"symbol":"AAPL","quoteType":"EQUITY","exchange":"NMS","shortname":"Apple Inc."},
            {"symbol":"SAAPL=F","quoteType":"FUTURE","exchange":"CME","shortname":"Apple futures"},
            {"symbol":"APC.F","quoteType":"EQUITY","exchange":"FRA","shortname":"Apple Inc."},
            {"symbol":"QQQ","quoteType":"ETF","exchange":"NGM","shortname":"Invesco QQQ"},
            {"symbol":"BRK-B","quoteType":"EQUITY","exchange":"NYQ","shortname":"Berkshire"}
        ]});
        let got = parse_search(&v);
        let codes: Vec<&str> = got.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(codes, ["AAPL", "QQQ", "BRK-B"]);
    }

    /// Reads the real source (network), with the app's own User-Agent. Run by hand:
    ///   cargo test --lib us_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn us_live_daily_bars_and_index_quotes() {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(concat!("SmallStocks-TW/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap();
        let month = crate::daily::months(crate::core::now());
        for code in ["AAPL", "^SOX"] {
            for m in &month {
                let s = fetch_daily(&client, code, m).unwrap();
                let last = s.days.last().unwrap();
                println!(
                    "{code} {m}: {} days, last {} close {} ({:+.2}%)",
                    s.days.len(),
                    last.date,
                    last.close,
                    last.change_percent.unwrap_or(f64::NAN)
                );
                assert!(s.days.iter().all(|d| d.date.starts_with(m.as_str())));
            }
        }
        let codes: Vec<String> = ["AAPL", "^SOX", "^IXIC", "^GSPC", "^DJI"]
            .map(String::from)
            .to_vec();
        let v: Value = client
            .get(spark_url(&codes))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let s = parse_spark(&v, crate::core::now()).unwrap();
        for q in &s.quotes {
            println!("{} {} {:?}", q.symbol, q.name, q.price);
        }
        assert_eq!(s.quotes.len(), 5);
    }
}
