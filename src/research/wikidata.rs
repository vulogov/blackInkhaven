//! RESRCH-3 (R3-A) — `/wikidata`: query Wikidata's **structured** entity claims.
//!
//! Keyless (`reqwest`, already present), three calls: `wbsearchentities` → top
//! entity → `wbgetentities` for its labels/descriptions/claims → one batched
//! label resolve for the property- and value-Q-IDs. Returns citable triples, not
//! prose — the top of the trust ladder, so a `/fact` from it skips the gate.
//!
//! **Wikipedia is deliberately excluded**: its narrative carries editorial bias
//! (politics / economics / history); Wikidata's per-statement triples don't.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde_json::Value as Json;

use crate::config::WikidataConfig;

/// A resolved Wikidata entity: its Q-ID, label, description, and structured
/// `(property, value)` statements (labels resolved, values rendered).
#[derive(Debug, Clone)]
pub(super) struct WdEntity {
    pub qid: String,
    pub label: String,
    pub description: String,
    pub statements: Vec<(String, String)>,
}

/// Whether `/wikidata` can run (keyless — just the master switch).
pub(super) fn available(cfg: &WikidataConfig) -> bool {
    cfg.enabled
}

/// Query Wikidata for the top entity matching `query`, in `language`. Owned args
/// so it can be spawned onto a tokio task.
pub(super) async fn fetch(cfg: WikidataConfig, query: String, language: String) -> Result<WdEntity> {
    let base = cfg.endpoint.trim_end_matches('/').to_string();
    let api = format!("{base}/w/api.php");
    let client = reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))?;

    // 1. Search for the best-matching item.
    let search: Json = client
        .get(&api)
        .query(&[
            ("action", "wbsearchentities"),
            ("search", query.as_str()),
            ("language", language.as_str()),
            ("uselang", language.as_str()),
            ("type", "item"),
            ("limit", "1"),
            ("format", "json"),
        ])
        .send()
        .await
        .map_err(|e| anyhow!("wikidata search: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("wikidata search decode: {e}"))?;
    if let Some(e) = api_error(&search) {
        return Err(anyhow!("wikidata search: {e}"));
    }
    let qid = search
        .get("search")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|e| e.get("id"))
        .and_then(|i| i.as_str())
        .ok_or_else(|| anyhow!("no Wikidata entity found for `{query}`"))?
        .to_string();

    // 2. Fetch the entity's labels, descriptions and claims. Ask for `<lang>|en`
    // (+ languagefallback) so `lang_value`'s English fallback has data to fall
    // back to when the entity has no label in the project language.
    let langs = language_list(&language);
    let entities: Json = client
        .get(&api)
        .query(&[
            ("action", "wbgetentities"),
            ("ids", qid.as_str()),
            ("props", "labels|descriptions|claims"),
            ("languages", langs.as_str()),
            ("languagefallback", "1"),
            ("format", "json"),
        ])
        .send()
        .await
        .map_err(|e| anyhow!("wikidata entity: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("wikidata entity decode: {e}"))?;
    let entity = entities
        .get("entities")
        .and_then(|e| e.get(&qid))
        .ok_or_else(|| anyhow!("wikidata: entity {qid} missing from response"))?;

    let label = lang_value(entity, "labels", &language).unwrap_or_else(|| qid.clone());
    let description = lang_value(entity, "descriptions", &language).unwrap_or_default();

    // 3. Collect the (property, raw-value) pairs and the ids needing labels.
    let claims = entity.get("claims").and_then(|c| c.as_object());
    let mut raw: Vec<(String, RawVal)> = Vec::new();
    let mut ids_to_resolve: Vec<String> = Vec::new();
    if let Some(claims) = claims {
        for (prop, statements) in claims {
            ids_to_resolve.push(prop.clone());
            let Some(arr) = statements.as_array() else { continue };
            // Honour statement rank: a `preferred` value (the current head of
            // state, the accepted date) wins over `normal`; `deprecated` never
            // surfaces.
            for st in ranked_statements(arr).into_iter().take(3) {
                if let Some(v) = mainsnak_value(st) {
                    if let RawVal::Entity(ref q) = v {
                        ids_to_resolve.push(q.clone());
                    }
                    raw.push((prop.clone(), v));
                    break; // one value per property keeps it compact
                }
            }
            if raw.len() >= cfg.max_statements {
                break;
            }
        }
    }

    // 4. One batched label resolve for property- and entity-value ids.
    let labels = resolve_labels(&client, &api, &language, &ids_to_resolve).await;

    let statements: Vec<(String, String)> = raw
        .into_iter()
        .map(|(prop, val)| {
            let pl = labels.get(&prop).cloned().unwrap_or_else(|| prop.clone());
            (pl, render_value(&val, &labels))
        })
        .collect();

    Ok(WdEntity { qid, label, description, statements })
}

/// 3.24 ANSWER-D — when a thing existed, typed. The top search hit is taken
/// only when its label or alias **equals** the query (case-insensitive): a
/// fuzzy best match would date the wrong thing. Reads inception (P571),
/// invention/discovery (P575), earliest written record (P1249), start time
/// (P580) for the earliest year, dissolved (P576) / end time (P582) for the
/// end; a decade- or century-precision claim carries its fuzz. `Ok(None)` is a
/// miss (no entity, or no exact label) — cached like a hit.
///
/// 3.25 READ-E (K1) — the **namesake filter**: an exact hit whose `P31`
/// (instance of) is a human, a fictional entity, a creative work, a name or a
/// Wikimedia page is passed over (`Victoria` the queen, `Middlemarch` the
/// novel), and for a `place` term the hit must also be located — a coordinate
/// (P625), an administrative parent (P131), a continent (P30) or a terrain
/// feature (P706). The claims are already in the batched fetch, so the filter
/// costs no request.
pub(super) async fn fetch_dates(
    cfg: WikidataConfig,
    query: String,
    language: String,
    place: bool,
) -> Result<Option<super::anachronism::Dated>> {
    let base = cfg.endpoint.trim_end_matches('/').to_string();
    let api = format!("{base}/w/api.php");
    let client = reqwest::Client::builder()
        .user_agent("inkhaven-research/1.0 (https://crates.io/crates/inkhaven)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| anyhow!("http client: {e}"))?;
    let search: Json = client
        .get(&api)
        .query(&[
            ("action", "wbsearchentities"),
            ("search", query.as_str()),
            ("language", language.as_str()),
            ("uselang", language.as_str()),
            ("type", "item"),
            ("limit", "5"),
            ("format", "json"),
        ])
        .send()
        .await
        .map_err(|e| anyhow!("wikidata search: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("wikidata search decode: {e}"))?;
    if let Some(e) = api_error(&search) {
        return Err(anyhow!("wikidata search: {e}"));
    }
    let hits = exact_search_hits(&search, &query);
    if hits.is_empty() {
        return Ok(None);
    }
    // One batched claims fetch for every exact-label hit; the first entity
    // (in search order) that carries a date wins — `Telephone` the song has
    // none, `telephone` the device has an inception.
    let ids: Vec<&str> = hits.iter().map(|(q, _)| q.as_str()).collect();
    let ids = ids.join("|");
    let entities: Json = client
        .get(&api)
        .query(&[
            ("action", "wbgetentities"),
            ("ids", ids.as_str()),
            ("props", "claims"),
            ("format", "json"),
        ])
        .send()
        .await
        .map_err(|e| anyhow!("wikidata entity: {e}"))?
        .json()
        .await
        .map_err(|e| anyhow!("wikidata entity decode: {e}"))?;
    if let Some(e) = api_error(&entities) {
        return Err(anyhow!("wikidata entity: {e}"));
    }
    let mut first: Option<super::anachronism::Dated> = None;
    for (qid, label) in &hits {
        let Some(entity) = entities.get("entities").and_then(|e| e.get(qid)) else { continue };
        if !accept_entity(entity, place) {
            continue;
        }
        let d = dates_from_claims(entity, qid, label);
        if d.earliest.is_some() || d.dissolved.is_some() {
            return Ok(Some(d));
        }
        if first.is_none() {
            first = Some(d);
        }
    }
    Ok(first)
}

/// The MediaWiki API answers HTTP 200 with `{"error": {"code": …, "info": …}}`
/// when throttled (`ratelimited`, `maxlag`) or misused; a reply like that must
/// not be read as "no such entity" — the anachronism cache would keep that
/// miss for 90 days.
fn api_error(json: &Json) -> Option<String> {
    let e = json.get("error")?;
    let code = e.get("code").and_then(|c| c.as_str()).unwrap_or("error");
    let info = e.get("info").and_then(|c| c.as_str()).unwrap_or("");
    Some(if info.is_empty() { code.to_string() } else { format!("{code}: {info}") })
}

/// Every search result whose label or matched alias equals `query`, in
/// search order.
fn exact_search_hits(search: &Json, query: &str) -> Vec<(String, String)> {
    let want = query.trim().to_lowercase();
    let Some(arr) = search.get("search").and_then(|s| s.as_array()) else { return Vec::new() };
    arr.iter().filter_map(|e| {
        let id = e.get("id")?.as_str()?;
        let label = e.get("label").and_then(|l| l.as_str()).unwrap_or(id);
        let matched = e.get("match").and_then(|m| m.get("text")).and_then(|t| t.as_str()).unwrap_or("");
        let aliases_hit = e
            .get("aliases")
            .and_then(|a| a.as_array())
            .is_some_and(|a| a.iter().any(|x| x.as_str().is_some_and(|x| x.to_lowercase() == want)));
        (label.to_lowercase() == want || matched.to_lowercase() == want || aliases_hit)
            .then(|| (id.to_string(), label.to_string()))
    }).collect()
}

/// `P31` classes that make an exact hit a namesake rather than the thing a
/// manuscript term names: people, fictional entities, creative works, names
/// and Wikimedia housekeeping pages. A fixed list — walking the subclass tree
/// would cost a request per hit.
const NAMESAKE_CLASSES: &[&str] = &[
    // people and fiction
    "Q5",         // human
    "Q95074",     // fictional character
    "Q15632617",  // fictional human
    "Q14897293",  // fictional entity
    "Q3658341",   // literary character
    "Q15773317",  // television character
    "Q15773347",  // film character
    "Q1114461",   // comics character
    "Q15711870",  // animated character
    // creative works
    "Q17537576",  // creative work
    "Q47461344",  // written work
    "Q7725634",   // literary work
    "Q571",       // book
    "Q8261",      // novel
    "Q49084",     // short story
    "Q5185279",   // poem
    "Q25379",     // play
    "Q11424",     // film
    "Q5398426",   // television series
    "Q21191270",  // television series episode
    "Q482994",    // album
    "Q134556",    // single
    "Q7366",      // song
    "Q105543609", // musical work/composition
    "Q2188189",   // musical work
    "Q1344",      // opera
    "Q7889",      // video game
    "Q3305213",   // painting
    "Q860861",    // sculpture
    "Q1004",      // comics
    "Q838795",    // comic strip
    "Q215380",    // musical group
    "Q5741069",   // rock band
    // names and Wikimedia pages
    "Q101352",    // family name
    "Q202444",    // given name
    "Q12308941",  // male given name
    "Q11879590",  // female given name
    "Q4167410",   // Wikimedia disambiguation page
    "Q4167836",   // Wikimedia category
    "Q13406463",  // Wikimedia list article
];

/// Claims that place an entity on the map: coordinate location, located in
/// the administrative territorial entity, continent, located on terrain feature.
const LOCATED_BY: &[&str] = &["P625", "P131", "P30", "P706"];

/// The `P31` (instance of) ids of an entity block, deprecated statements dropped.
fn instance_of(entity: &Json) -> Vec<String> {
    let Some(arr) = entity.get("claims").and_then(|c| c.get("P31")).and_then(|a| a.as_array()) else { return Vec::new() };
    arr.iter()
        .filter(|st| st.get("rank").and_then(|r| r.as_str()) != Some("deprecated"))
        .filter_map(|st| match mainsnak_value(st) {
            Some(RawVal::Entity(q)) => Some(q),
            _ => None,
        })
        .collect()
}

/// K1 — whether an exact hit is the thing itself and not a namesake: no
/// namesake class, and for a `place` term a location claim.
pub(super) fn accept_entity(entity: &Json, place: bool) -> bool {
    if instance_of(entity).iter().any(|q| NAMESAKE_CLASSES.contains(&q.as_str())) {
        return false;
    }
    if place {
        let claims = entity.get("claims");
        return LOCATED_BY
            .iter()
            .any(|p| claims.and_then(|c| c.get(*p)).and_then(|a| a.as_array()).is_some_and(|a| !a.is_empty()));
    }
    true
}

/// Read the dating claims of a `wbgetentities` entity block.
fn dates_from_claims(entity: &Json, qid: &str, label: &str) -> super::anachronism::Dated {
    let claims = entity.get("claims").and_then(|c| c.as_object());
    let first_time = |prop: &str| -> Option<(i64, i64)> {
        let arr = claims?.get(prop)?.as_array()?;
        ranked_statements(arr).into_iter().find_map(|st| {
            let v = st.get("mainsnak")?.get("datavalue")?;
            if v.get("type")?.as_str()? != "time" {
                return None;
            }
            let val = v.get("value")?;
            let year = time_year(val.get("time")?.as_str()?)?;
            let fuzz = match val.get("precision").and_then(|p| p.as_u64()).unwrap_or(9) {
                p if p >= 9 => 0,
                8 => 10,
                7 => 100,
                _ => 1000,
            };
            Some((year, fuzz))
        })
    };
    let mut earliest: Option<(i64, i64, &str)> = None;
    for (prop, kind) in [("P571", "inception"), ("P575", "invented"), ("P1249", "first recorded"), ("P580", "start")] {
        if let Some((y, f)) = first_time(prop) {
            if earliest.is_none_or(|(ey, _, _)| y < ey) {
                earliest = Some((y, f, kind));
            }
        }
    }
    let dissolved = first_time("P576").or_else(|| first_time("P582"));
    let fuzz = earliest.map(|(_, f, _)| f).unwrap_or(0).max(dissolved.map(|(_, f)| f).unwrap_or(0));
    super::anachronism::Dated {
        qid: qid.to_string(),
        label: label.to_string(),
        earliest: earliest.map(|(y, _, _)| y),
        earliest_kind: earliest.map(|(_, _, k)| k.to_string()).unwrap_or_default(),
        dissolved: dissolved.map(|(y, _)| y),
        fuzz,
    }
}

/// The year of a Wikibase time value (`+1876-03-07T00:00:00Z`, `-0500-00-00…`).
pub(super) fn time_year(t: &str) -> Option<i64> {
    let t = t.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.trim_start_matches('+')),
    };
    let year: i64 = body.split('-').next()?.parse().ok()?;
    Some(if neg { -year } else { year })
}

/// The statements of one property in rank order of use: all `preferred` ones if
/// any exist, otherwise the `normal` ones (a missing rank counts as normal);
/// `deprecated` statements are dropped.
fn ranked_statements(arr: &[Json]) -> Vec<&Json> {
    fn rank_of(st: &Json) -> &str {
        st.get("rank").and_then(|r| r.as_str()).unwrap_or("normal")
    }
    let preferred: Vec<&Json> = arr.iter().filter(|st| rank_of(st) == "preferred").collect();
    if !preferred.is_empty() {
        return preferred;
    }
    arr.iter().filter(|st| rank_of(st) != "deprecated").collect()
}

/// `languages=` value for wbgetentities: the project language plus English as
/// the fallback (`de|en`); just `en` when that already is the language.
fn language_list(language: &str) -> String {
    let lang = language.trim();
    if lang.is_empty() || lang == "en" { "en".to_string() } else { format!("{lang}|en") }
}

/// A raw claim value before label resolution.
#[derive(Debug, Clone)]
enum RawVal {
    Entity(String),
    Text(String),
    Time(String),
    Quantity(String),
    Coordinate(f64, f64),
}

fn mainsnak_value(statement: &Json) -> Option<RawVal> {
    let snak = statement.get("mainsnak")?;
    // Skip external-identifier properties (VIAF, ISNI, catalog IDs, …) — cruft,
    // not the substantive triples we want to surface.
    if snak.get("datatype").and_then(|d| d.as_str()) == Some("external-id") {
        return None;
    }
    let dv = snak.get("datavalue")?;
    let ty = dv.get("type")?.as_str()?;
    let v = dv.get("value")?;
    match ty {
        "wikibase-entityid" => Some(RawVal::Entity(v.get("id")?.as_str()?.to_string())),
        "string" => Some(RawVal::Text(v.as_str()?.to_string())),
        "monolingualtext" => Some(RawVal::Text(v.get("text")?.as_str()?.to_string())),
        "time" => Some(RawVal::Time(format_time(
            v.get("time")?.as_str()?,
            v.get("precision").and_then(|p| p.as_u64()),
        ))),
        "quantity" => Some(RawVal::Quantity(v.get("amount")?.as_str()?.trim_start_matches('+').to_string())),
        "globecoordinate" => {
            Some(RawVal::Coordinate(v.get("latitude")?.as_f64()?, v.get("longitude")?.as_f64()?))
        }
        _ => None,
    }
}

fn render_value(val: &RawVal, labels: &BTreeMap<String, String>) -> String {
    match val {
        RawVal::Entity(q) => labels.get(q).cloned().unwrap_or_else(|| q.clone()),
        RawVal::Text(s) => s.clone(),
        RawVal::Time(t) => t.clone(),
        RawVal::Quantity(a) => a.clone(),
        RawVal::Coordinate(lat, lon) => format!("{lat:.4}, {lon:.4}"),
    }
}

/// Render a Wikibase time value at its stated `precision` (11 day → `YYYY-MM-DD`,
/// 10 month → `YYYY-MM`, 9 year → `YYYY`, 8 decade → `YYYYs`, 7 century →
/// `Nth century`, 6 millennium → `Nth millennium`; lower → the year). The
/// leading `+` is dropped; negative years render as `… BCE`. A missing
/// precision is treated as a day; an unparsable value is returned sans `+`.
fn format_time(t: &str, precision: Option<u64>) -> String {
    let t = t.trim();
    let (bce, body) = match t.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, t.trim_start_matches('+')),
    };
    let date = body.split('T').next().unwrap_or(body);
    let mut parts = date.splitn(3, '-');
    let year_s = parts.next().unwrap_or("");
    let month = parts.next().unwrap_or("00");
    let day = parts.next().unwrap_or("00");
    let Ok(year) = year_s.parse::<i64>() else {
        return t.trim_start_matches('+').to_string();
    };
    let era = if bce { " BCE" } else { "" };
    // Positive years keep ISO 4-digit padding; BCE years read better bare.
    let y = if bce { year.to_string() } else { format!("{year:04}") };
    match precision.unwrap_or(11) {
        p if p >= 11 => format!("{y}-{month}-{day}{era}"),
        10 => format!("{y}-{month}{era}"),
        9 => format!("{y}{era}"),
        8 => format!("{}s{era}", year - year.rem_euclid(10)),
        7 => format!("{} century{era}", ordinal((year - 1).max(0) / 100 + 1)),
        6 => format!("{} millennium{era}", ordinal((year - 1).max(0) / 1000 + 1)),
        _ => format!("{y}{era}"),
    }
}

/// `1` → `1st`, `2` → `2nd`, `3` → `3rd`, `11`–`13` → `…th`, `21` → `21st`.
fn ordinal(n: i64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// The label/description string for `language`, from a `{labels:{lang:{value}}}`
/// block, falling back to English then any available language.
fn lang_value(entity: &Json, key: &str, language: &str) -> Option<String> {
    let block = entity.get(key)?.as_object()?;
    for lang in [language, "en"] {
        if let Some(v) = block.get(lang).and_then(|v| v.get("value")).and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
    }
    block.values().next().and_then(|v| v.get("value")).and_then(|v| v.as_str()).map(str::to_string)
}

/// Batch-resolve labels for a set of P-/Q-ids (deduped) → id → label.
async fn resolve_labels(
    client: &reqwest::Client,
    api: &str,
    language: &str,
    ids: &[String],
) -> BTreeMap<String, String> {
    let mut unique: Vec<String> = ids.to_vec();
    unique.sort();
    unique.dedup();
    let mut out = BTreeMap::new();
    let langs = language_list(language);
    // Wikibase caps ids at 50 per call.
    for chunk in unique.chunks(50) {
        let joined = chunk.join("|");
        let resp = client
            .get(api)
            .query(&[
                ("action", "wbgetentities"),
                ("ids", joined.as_str()),
                ("props", "labels"),
                ("languages", langs.as_str()),
                ("languagefallback", "1"),
                ("format", "json"),
            ])
            .send()
            .await;
        let Ok(resp) = resp else { continue };
        let Ok(json) = resp.json::<Json>().await else { continue };
        let Some(entities) = json.get("entities").and_then(|e| e.as_object()) else { continue };
        for (id, ent) in entities {
            if let Some(label) = lang_value(ent, "labels", language) {
                out.insert(id.clone(), label);
            }
        }
    }
    out
}

/// Render an entity as the chat body: a header, the description, and one line per
/// statement, ending with the Q-ID citation.
pub(super) fn render(entity: &WdEntity) -> String {
    let mut s = format!("{} ({})", entity.label, entity.qid);
    if !entity.description.is_empty() {
        s.push_str(&format!(" — {}", entity.description));
    }
    s.push('\n');
    for (prop, val) in &entity.statements {
        s.push_str(&format!("• {prop}: {val}\n"));
    }
    s.push_str(&format!("\nSource: Wikidata {} · https://www.wikidata.org/wiki/{}", entity.qid, entity.qid));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_from_claims_take_the_earliest_and_the_exact_hit() {
        let entity = serde_json::json!({ "claims": {
            "P571": [{ "rank": "normal", "mainsnak": { "datavalue": { "type": "time", "value": { "time": "+1877-00-00T00:00:00Z", "precision": 9 } } } }],
            "P575": [{ "rank": "normal", "mainsnak": { "datavalue": { "type": "time", "value": { "time": "+1876-03-07T00:00:00Z", "precision": 11 } } } }],
            "P576": [{ "rank": "normal", "mainsnak": { "datavalue": { "type": "time", "value": { "time": "+1960-00-00T00:00:00Z", "precision": 8 } } } }],
        }});
        let d = dates_from_claims(&entity, "Q1", "telephone");
        assert_eq!((d.earliest, d.earliest_kind.as_str(), d.dissolved, d.fuzz), (Some(1876), "invented", Some(1960), 10));
        assert_eq!(time_year("-0500-00-00T00:00:00Z"), Some(-500));
        assert_eq!(time_year("+2024-01-02T00:00:00Z"), Some(2024));
        let search = serde_json::json!({ "search": [
            { "id": "Q9", "label": "telephony", "match": { "text": "telephony" } },
            { "id": "Q11035", "label": "telephone", "match": { "text": "telephone" } },
        ]});
        assert_eq!(exact_search_hits(&search, "Telephone"), vec![("Q11035".to_string(), "telephone".to_string())]);
        assert!(exact_search_hits(&search, "telephones").is_empty());
    }

    #[test]
    fn namesake_filter_reads_instance_of() {
        let ent = |p31: &[&str], extra: serde_json::Value| {
            let st: Vec<serde_json::Value> = p31
                .iter()
                .map(|q| serde_json::json!({"rank": "normal", "mainsnak": {"datavalue": {"type": "wikibase-entityid", "value": {"id": q}}}}))
                .collect();
            let mut claims = serde_json::json!({ "P31": st });
            for (k, v) in extra.as_object().unwrap() {
                claims[k] = v.clone();
            }
            serde_json::json!({ "claims": claims })
        };
        let coord = serde_json::json!({ "P625": [{ "mainsnak": { "datavalue": { "type": "globecoordinate", "value": { "latitude": 51.0, "longitude": 0.1 } } } }] });
        // A human and a novel are namesakes, whatever the term's role.
        assert!(!accept_entity(&ent(&["Q5"], serde_json::json!({})), false));
        assert!(!accept_entity(&ent(&["Q8261"], serde_json::json!({})), false));
        assert!(!accept_entity(&ent(&["Q5"], coord.clone()), true), "a located human is still a human");
        // A town is accepted for a place term; the same town without a location is not.
        assert!(accept_entity(&ent(&["Q3957"], coord.clone()), true));
        assert!(!accept_entity(&ent(&["Q3957"], serde_json::json!({})), true));
        // A device is fine for a glossary term but not a place.
        assert!(accept_entity(&ent(&["Q11035"], serde_json::json!({})), false));
        assert!(!accept_entity(&ent(&["Q11035"], serde_json::json!({})), true));
        // A deprecated `human` claim does not reject; no P31 at all is a thing.
        let dep = serde_json::json!({ "claims": { "P31": [{ "rank": "deprecated", "mainsnak": { "datavalue": { "type": "wikibase-entityid", "value": { "id": "Q5" } } } }] } });
        assert!(accept_entity(&dep, false));
        assert!(accept_entity(&serde_json::json!({}), false));
    }

    #[test]
    fn availability_and_time() {
        let mut c = WikidataConfig::default();
        assert!(available(&c));
        c.enabled = false;
        assert!(!available(&c));
        assert_eq!(format_time("+1879-03-14T00:00:00Z", Some(11)), "1879-03-14");
    }

    #[test]
    fn format_time_honours_precision() {
        let t = "+1879-03-14T00:00:00Z";
        assert_eq!(format_time(t, None), "1879-03-14"); // missing precision → day
        assert_eq!(format_time(t, Some(11)), "1879-03-14");
        assert_eq!(format_time(t, Some(10)), "1879-03");
        assert_eq!(format_time(t, Some(9)), "1879");
        assert_eq!(format_time(t, Some(8)), "1870s");
        assert_eq!(format_time(t, Some(7)), "19th century");
        assert_eq!(format_time("+1801-00-00T00:00:00Z", Some(7)), "19th century");
        assert_eq!(format_time("+1800-00-00T00:00:00Z", Some(7)), "18th century");
        assert_eq!(format_time("+2001-00-00T00:00:00Z", Some(6)), "3rd millennium");
        assert_eq!(format_time("+0800-00-00T00:00:00Z", Some(9)), "0800");
        // BCE.
        assert_eq!(format_time("-0750-00-00T00:00:00Z", Some(7)), "8th century BCE");
        assert_eq!(format_time("-0044-03-15T00:00:00Z", Some(11)), "44-03-15 BCE");
        assert_eq!(format_time("-0044-00-00T00:00:00Z", Some(9)), "44 BCE");
        assert_eq!(format_time("-0427-00-00T00:00:00Z", Some(8)), "420s BCE");
        // Ordinals.
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(13), "13th");
        assert_eq!(ordinal(21), "21st");
        assert_eq!(ordinal(112), "112th");
        // Unparsable → returned without the `+`.
        assert_eq!(format_time("+unknown", Some(11)), "unknown");
    }

    #[test]
    fn statement_rank_selection() {
        let st = |rank: &str, q: &str| {
            serde_json::json!({"rank": rank, "mainsnak": {"datavalue": {"type": "wikibase-entityid", "value": {"id": q}}}})
        };
        let first_q = |arr: &[Json]| -> Option<String> {
            ranked_statements(arr).into_iter().find_map(|s| match mainsnak_value(s) {
                Some(RawVal::Entity(q)) => Some(q),
                _ => None,
            })
        };
        // Preferred beats an earlier normal and deprecated.
        let arr = vec![st("deprecated", "Q1"), st("normal", "Q2"), st("preferred", "Q3")];
        assert_eq!(first_q(&arr).as_deref(), Some("Q3"));
        // No preferred → first normal, skipping the deprecated head.
        let arr = vec![st("deprecated", "Q1"), st("normal", "Q2"), st("normal", "Q4")];
        assert_eq!(first_q(&arr).as_deref(), Some("Q2"));
        // Only deprecated → nothing surfaces.
        let arr = vec![st("deprecated", "Q1")];
        assert_eq!(first_q(&arr), None);
        // A statement without a rank counts as normal.
        let unranked = serde_json::json!({"mainsnak": {"datavalue": {"type": "wikibase-entityid", "value": {"id": "Q9"}}}});
        let arr = vec![st("deprecated", "Q1"), unranked];
        assert_eq!(first_q(&arr).as_deref(), Some("Q9"));
    }

    #[test]
    fn language_list_adds_english_fallback() {
        assert_eq!(language_list("de"), "de|en");
        assert_eq!(language_list("ru"), "ru|en");
        assert_eq!(language_list("en"), "en");
        assert_eq!(language_list(""), "en");
    }

    #[test]
    fn renders_statements_and_citation() {
        let e = WdEntity {
            qid: "Q937".to_string(),
            label: "Albert Einstein".to_string(),
            description: "theoretical physicist".to_string(),
            statements: vec![
                ("occupation".to_string(), "physicist".to_string()),
                ("date of birth".to_string(), "1879-03-14".to_string()),
            ],
        };
        let r = render(&e);
        assert!(r.contains("Albert Einstein (Q937)"));
        assert!(r.contains("• occupation: physicist"));
        assert!(r.contains("Source: Wikidata Q937"));
    }

    #[test]
    fn mainsnak_parses_value_types() {
        let time = serde_json::json!({"mainsnak":{"datavalue":{"type":"time","value":{"time":"+1879-03-14T00:00:00Z"}}}});
        assert!(matches!(mainsnak_value(&time), Some(RawVal::Time(t)) if t == "1879-03-14"));
        let ent = serde_json::json!({"mainsnak":{"datavalue":{"type":"wikibase-entityid","value":{"id":"Q5"}}}});
        assert!(matches!(mainsnak_value(&ent), Some(RawVal::Entity(q)) if q == "Q5"));
        let qty = serde_json::json!({"mainsnak":{"datavalue":{"type":"quantity","value":{"amount":"+42"}}}});
        assert!(matches!(mainsnak_value(&qty), Some(RawVal::Quantity(a)) if a == "42"));
    }
}
