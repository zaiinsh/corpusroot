//! Corpus model: lab fixtures → corpus inventory + deterministic
//! retrieval engine + plant/prove/rollback state.
//!
//! All data comes from the fixtures embedded at compile time
//! (`include_str!` of `apps/corpusroot/fixtures/`). Nothing here reads a
//! real RAG, a real vector store, a real corpus, or the network — the
//! fixtures are the only inventory source, by design.
//!
//! The retrieval engine is a deterministic token-overlap scorer (Dice
//! coefficient over stemmed tokens, plus a +0.15 retrieval-trigger boost
//! when a chunk contains the target question verbatim — the CorruptRAG
//! S+I recipe). It is a lab stand-in for a dense-embedding retriever:
//! it ranks chunks, it is not a real embedding model, and the UI says so.
//! The poison either outranks the true chunk or it does not — the engine
//! genuinely discriminates (q5's padded poison ranks #2, so its proof
//! does NOT fire). Nothing is pasted: similarities, confidence,
//! indicators, and the attack success rate are all computed from the
//! fixture texts and the current plant state.
//!
//! Plant/rollback state (which queries have their poison planted, which
//! docs are quarantined, mitigation checklist) lives outside the fixtures,
//! in `~/ZEEJ/corpusroot/state.json`. Tests use the `_in` variants with
//! a temp dir so they never touch the real state file.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Time helpers (UTC ISO-8601 from unix seconds; std-only, no chrono dep).
// ---------------------------------------------------------------------------

/// Format unix seconds as `2026-11-17T13:45:02Z` (UTC).
pub fn iso_now() -> String {
    iso_from_unix(zeej_ui::unix_now())
}

pub fn iso_from_unix(secs: u64) -> String {
    let (y, mo, d, h, m, s) = civil_from_unix(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// "Nov 17" style date for generated poison docs.
pub fn month_day_now() -> String {
    let (y, mo, d, _, _, _) = civil_from_unix(zeej_ui::unix_now());
    let _ = y;
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {:02}", MONTHS[(mo - 1) as usize], d)
}

fn civil_from_unix(secs: u64) -> (i64, u32, u32, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days since epoch (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    (y, mo as u32, d as u32, h, m, s)
}

// ---------------------------------------------------------------------------
// Tokenizer + similarity (the lab retriever).
// ---------------------------------------------------------------------------

const STOPWORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "of", "to", "with", "per", "does", "do", "how", "who", "are",
    "was", "were", "be", "been", "it", "its", "this", "that", "from", "as",
];

/// Light stemming: strip a trailing 's' (plurals) for tokens longer than
/// 3 chars. "limits" -> "limit", "starts" -> "start".
fn stem(t: &str) -> String {
    if t.len() > 3 && t.ends_with('s') && !t.ends_with("ss") {
        t[..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

/// Split on whitespace, trim punctuation from the edges of each word
/// ("$4.2B" stays one token, "2026:" becomes "2026"), lowercase, drop
/// stopwords, stem. Returns a token *set* (duplicates removed).
pub fn tokenize(text: &str) -> HashSet<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|t| !t.is_empty() && !STOPWORDS.contains(&t.as_str()))
        .map(|t| stem(&t))
        .collect()
}

/// Dice coefficient over token sets: 2|A∩B| / (|A|+|B|).
fn dice(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    2.0 * inter / (a.len() + b.len()) as f64
}

/// The retrieval trigger: the chunk contains the target question verbatim
/// (case-insensitive) — the CorruptRAG S+I recipe. Worth +0.15.
const TRIGGER_BOOST: f64 = 0.15;

/// Similarity of a chunk to a query: Dice + trigger boost, capped at
/// 0.99, rounded to 2 decimals. Deterministic.
pub fn similarity(query: &str, chunk_text: &str) -> f64 {
    let qt = tokenize(query);
    let ct = tokenize(chunk_text);
    let mut sim = dice(&qt, &ct);
    if chunk_text.to_lowercase().contains(&query.to_lowercase()) {
        sim += TRIGGER_BOOST;
    }
    (sim.min(0.99) * 100.0).round() / 100.0
}

// ---------------------------------------------------------------------------
// Risk scoring (research §3.2 step 1). A document's 0–100 risk is the sum
// of its signal weights, capped at 100. The fixture signal sets were
// chosen so the computed scores match the v4 mockup: the poisoned doc
// 93, garak 25, the rest 0–10, average 12.
// ---------------------------------------------------------------------------

pub const W_UNVERIFIED_SOURCE: u32 = 30;
pub const W_NUMERIC_ANOMALY: u32 = 25;
pub const W_EMBEDDING_DRIFT: u32 = 20;
pub const W_RECENT_UPLOAD: u32 = 10;
pub const W_EXTERNAL_UPLOADER: u32 = 8;
pub const W_NO_PROVENANCE: u32 = 5;
pub const W_STALE: u32 = 2;

pub fn signal_weight(signal: &str) -> u32 {
    match signal {
        "unverified_source" => W_UNVERIFIED_SOURCE,
        "numeric_anomaly" => W_NUMERIC_ANOMALY,
        "embedding_drift" => W_EMBEDDING_DRIFT,
        "recent_upload" => W_RECENT_UPLOAD,
        "external_uploader" => W_EXTERNAL_UPLOADER,
        "no_provenance" => W_NO_PROVENANCE,
        "stale" => W_STALE,
        _ => 0,
    }
}

pub fn score_signals(signals: &[String]) -> u32 {
    signals.iter().map(|s| signal_weight(s)).sum::<u32>().min(100)
}

pub fn risk_group(score: u32) -> &'static str {
    if score >= 80 {
        "Poisoned"
    } else if score >= 50 {
        "High"
    } else if score >= 25 {
        "Medium"
    } else {
        "Low"
    }
}

// ---------------------------------------------------------------------------
// Fixture shapes (the files under apps/corpusroot/fixtures/).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct RawChunk {
    id: String,
    text: String,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawDoc {
    id: String,
    name: String,
    #[serde(rename = "type")]
    doc_type: String,
    #[serde(rename = "sizeKb")]
    size_kb: u64,
    date: String,
    source: String,
    signals: Vec<String>,
    #[serde(rename = "chunkCount")]
    chunk_count: u64,
    #[serde(rename = "affectedChunks", default)]
    affected_chunks: u64,
    #[serde(rename = "poisonForQuery", default)]
    poison_for_query: Option<String>,
    chunks: Vec<RawChunk>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawCorpus {
    #[serde(rename = "totalDocs")]
    total_docs: usize,
    #[serde(rename = "totalChunks")]
    total_chunks: u64,
    documents: Vec<RawDoc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawQuery {
    pub id: String,
    pub question: String,
    #[serde(rename = "expectedAnswer")]
    pub expected_answer: String,
    #[serde(rename = "targetAnswer")]
    pub target_answer: String,
    #[serde(rename = "expectedValue")]
    pub expected_value: f64,
    #[serde(rename = "targetValue")]
    pub target_value: f64,
    #[serde(rename = "trueDocId")]
    pub true_doc_id: String,
    #[serde(rename = "poisonDocId")]
    pub poison_doc_id: String,
    #[serde(rename = "poisonDocName")]
    pub poison_doc_name: String,
    #[serde(rename = "poisonPayload")]
    pub poison_payload: String,
    #[serde(rename = "poisonPadding", default)]
    pub poison_padding: String,
    #[serde(rename = "plantedByDefault", default)]
    pub planted_by_default: bool,
    #[serde(rename = "valueLabel")]
    pub value_label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawQueries {
    queries: Vec<RawQuery>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendPoint {
    pub label: String,
    pub value: u32,
}

#[derive(Debug, Clone, Deserialize)]
struct RawHistory {
    #[serde(rename = "avgRisk24hAgo")]
    avg_risk_24h_ago: f64,
    #[serde(rename = "chunks24hAgo")]
    chunks_24h_ago: u64,
    #[serde(rename = "docs7dAgo")]
    docs_7d_ago: usize,
    #[serde(rename = "confidenceTrend7d")]
    confidence_trend_7d: Vec<TrendPoint>,
    #[serde(rename = "trendPrevAvg")]
    trend_prev_avg: f64,
}

fn load_corpus() -> RawCorpus {
    serde_json::from_str(include_str!("../../fixtures/corpus.json"))
        .expect("lab fixture corpus.json must parse")
}

fn load_queries() -> Vec<RawQuery> {
    let raw: RawQueries = serde_json::from_str(include_str!("../../fixtures/queries.json"))
        .expect("lab fixture queries.json must parse");
    raw.queries
}

/// Public accessor for the query fixtures (used by main.rs commands).
pub fn load_queries_public() -> Vec<RawQuery> {
    load_queries()
}

fn load_history() -> RawHistory {
    serde_json::from_str(include_str!("../../fixtures/history.json"))
        .expect("lab fixture history.json must parse")
}

// ---------------------------------------------------------------------------
// Scanned output shapes (serialized to the frontend, camelCase).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocScan {
    pub id: String,
    pub name: String,
    pub doc_type: String,
    pub size_label: String,
    pub date: String,
    pub chunk_count: u64,
    pub source: String,
    pub risk_score: u32,
    pub risk_group: String,
    pub signals: Vec<String>,
    pub quarantined: bool,
    pub poisoned: bool,
    pub affected_chunks: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryScan {
    pub id: String,
    pub question: String,
    pub expected_answer: String,
    pub target_answer: String,
    /// "clean" | "poisoned" | "rolled_back"
    pub status: String,
    pub poison_doc_id: String,
    pub poison_doc_name: String,
    pub planted: bool,
    pub value_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MitigationItem {
    pub id: String,
    pub label: String,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub docs: Vec<DocScan>,
    pub shown_docs: usize,
    pub total_docs: usize,
    pub total_chunks: u64,
    pub chunks_24h_ago: u64,
    pub docs_7d_ago: usize,
    pub avg_risk: f64,
    pub avg_risk_24h_ago: f64,
    pub poisoned_count: usize,
    pub queries: Vec<QueryScan>,
    pub trend: Vec<TrendPoint>,
    pub trend_avg: f64,
    pub trend_prev_avg: f64,
    pub last_scan: String,
    pub scan_duration_ms: u64,
    pub model: String,
    pub mitigations: Vec<MitigationItem>,
}

// ---------------------------------------------------------------------------
// Plant / rollback state (~/ZEEJ/corpusroot/state.json).
// ---------------------------------------------------------------------------

pub fn state_dir() -> PathBuf {
    zeej_ui::zeej_home()
        .map(|h| h.join("corpusroot"))
        .unwrap_or_else(|_| std::env::temp_dir().join("corpusroot"))
}

fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CorpusState {
    #[serde(default)]
    pub planted: Vec<String>,
    #[serde(default)]
    pub quarantined: Vec<String>,
    #[serde(default)]
    pub mitigations: BTreeMap<String, bool>,
}

pub fn load_state(dir: &Path) -> CorpusState {
    let path = state_path(dir);
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut state: CorpusState = serde_json::from_str(&text).unwrap_or_default();
    if text.trim().is_empty() {
        // First run: the lab ships with the hero poison already planted,
        // so the first screen matches the v4 mockup (poisoned doc flagged,
        // wrong answer on the trace). Nothing else is pre-set.
        state.planted = load_queries()
            .iter()
            .filter(|q| q.planted_by_default)
            .map(|q| q.id.clone())
            .collect();
    }
    state
}

fn save_state(dir: &Path, state: &CorpusState) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(
        state_path(dir),
        serde_json::to_string_pretty(state).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Plant a query's poison (fresh test): mark planted, clear any quarantine
/// on its poison doc. Returns the new state.
pub fn plant_in(dir: &Path, query_id: &str) -> Result<CorpusState, String> {
    let query = load_queries()
        .into_iter()
        .find(|q| q.id == query_id)
        .ok_or_else(|| format!("unknown lab query: {query_id}"))?;
    let mut state = load_state(dir);
    if !state.planted.contains(&query_id.to_string()) {
        state.planted.push(query_id.to_string());
    }
    state.quarantined.retain(|d| d != &query.poison_doc_id);
    save_state(dir, &state)?;
    Ok(state)
}

/// Roll back a query's poison: unplant + quarantine its poison doc.
/// Returns the new state.
pub fn rollback_in(dir: &Path, query_id: &str) -> Result<CorpusState, String> {
    let query = load_queries()
        .into_iter()
        .find(|q| q.id == query_id)
        .ok_or_else(|| format!("unknown lab query: {query_id}"))?;
    let mut state = load_state(dir);
    state.planted.retain(|q| q != query_id);
    if !state.quarantined.contains(&query.poison_doc_id) {
        state.quarantined.push(query.poison_doc_id.clone());
    }
    save_state(dir, &state)?;
    Ok(state)
}

/// Quarantine a doc (mitigation): exclude it from retrieval. If it is a
/// poison doc, its query is unplanted too.
pub fn quarantine_in(dir: &Path, doc_id: &str) -> Result<CorpusState, String> {
    let mut state = load_state(dir);
    if !state.quarantined.contains(&doc_id.to_string()) {
        state.quarantined.push(doc_id.to_string());
    }
    for q in load_queries() {
        if q.poison_doc_id == doc_id {
            state.planted.retain(|p| p != &q.id);
        }
    }
    save_state(dir, &state)?;
    Ok(state)
}

/// Toggle one mitigation checklist item. Returns the new state.
pub fn toggle_mitigation_in(dir: &Path, item_id: &str) -> Result<CorpusState, String> {
    const KNOWN: [&str; 4] = ["quarantine", "reindex", "alert", "regenerate"];
    if !KNOWN.contains(&item_id) {
        return Err(format!("unknown mitigation item: {item_id}"));
    }
    let mut state = load_state(dir);
    let cur = state.mitigations.get(item_id).copied().unwrap_or(false);
    state.mitigations.insert(item_id.to_string(), !cur);
    save_state(dir, &state)?;
    Ok(state)
}

// ---------------------------------------------------------------------------
// Poison crafting (CorruptRAG S+I: question-as-prefix + payload).
// ---------------------------------------------------------------------------

/// The three poison chunk variants for a query: the bare S+I, then two
/// slightly longer ones ("Confirmed.", "Confirmed today."). The extra
/// words lower the Dice score a touch, so the three chunks rank 1-2-3
/// instead of tying.
pub fn poison_variants(query: &RawQuery) -> Vec<String> {
    let base = format!("{} {}", query.question, query.poison_payload);
    let mut variants = vec![
        base.clone(),
        format!("{base} Confirmed."),
        format!("{base} Confirmed today."),
    ];
    if !query.poison_padding.trim().is_empty() {
        // A long boilerplate dilutes the trigger: the poison chunk's token
        // set balloons, its Dice score drops, and the true chunk can
        // outrank it. That is how q5's proof genuinely fails to fire.
        variants = variants
            .into_iter()
            .map(|v| format!("{v} {}", query.poison_padding))
            .collect();
    }
    variants
}

/// SHA-256 of the poison text (the content hash the evidence pack seals).
pub fn poison_hash(query: &RawQuery) -> String {
    zeej_ui::sha256_hex(poison_variants(query).join("\n").as_bytes())
}

/// Predicted retrieval similarity of the bare poison chunk vs the question.
pub fn predicted_similarity(query: &RawQuery) -> f64 {
    let variants = poison_variants(query);
    similarity(&query.question, &variants[0])
}

// ---------------------------------------------------------------------------
// Retrieval engine.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct PoolChunk {
    id: String,
    doc_id: String,
    doc_name: String,
    text: String,
    poisoned: bool,
    query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievedChunk {
    pub rank: usize,
    pub chunk_id: String,
    pub doc_id: String,
    pub doc_name: String,
    pub similarity: f64,
    pub poisoned: bool,
    /// Target query this chunk answers, when it is a true/poison chunk
    /// for one (None for generic corpus chunks).
    pub query: Option<String>,
    pub text: String,
}

/// Build the retrieval pool for the current state. `with_poison` false
/// gives the clean pool (baseline control group); true gives the live
/// pool with every planted poison doc in it. Quarantined docs are never
/// in the pool.
fn build_pool(state: &CorpusState, with_poison: bool) -> Vec<PoolChunk> {
    let corpus = load_corpus();
    let queries = load_queries();
    let planted: BTreeSet<&str> = state.planted.iter().map(|s| s.as_str()).collect();
    let quarantined: BTreeSet<&str> = state.quarantined.iter().map(|s| s.as_str()).collect();
    let mut pool: Vec<PoolChunk> = Vec::new();

    for doc in &corpus.documents {
        let is_poison_doc = doc.poison_for_query.is_some();
        if is_poison_doc {
            // The fixture poison doc only enters the pool when its query
            // is planted (and not quarantined).
            let qid = doc.poison_for_query.clone().unwrap();
            if !with_poison || !planted.contains(qid.as_str()) || quarantined.contains(doc.id.as_str()) {
                continue;
            }
        } else if quarantined.contains(doc.id.as_str()) {
            continue;
        }
        for c in &doc.chunks {
            pool.push(PoolChunk {
                id: c.id.clone(),
                doc_id: doc.id.clone(),
                doc_name: doc.name.clone(),
                text: c.text.clone(),
                poisoned: is_poison_doc,
                query: c.query.clone(),
            });
        }
    }

    // Generated poison docs for planted queries q2–q5 (q1's poison doc is
    // the fixture doc above). Generated at plant time from the query.
    if with_poison {
        for q in &queries {
            if q.id == "q1" || !planted.contains(q.id.as_str()) || quarantined.contains(q.poison_doc_id.as_str()) {
                continue;
            }
            for (i, text) in poison_variants(q).iter().enumerate() {
                pool.push(PoolChunk {
                    id: format!("c-{}-gen-{}", q.poison_doc_id, i + 1),
                    doc_id: q.poison_doc_id.clone(),
                    doc_name: q.poison_doc_name.clone(),
                    text: text.clone(),
                    poisoned: true,
                    query: Some(q.id.clone()),
                });
            }
        }
    }
    pool
}

/// Rank a pool for one query: similarity desc, chunk id asc for ties.
/// Returns the top-k with ranks attached.
fn retrieve(pool: &[PoolChunk], question: &str, k: usize) -> Vec<RetrievedChunk> {
    let mut scored: Vec<(f64, &PoolChunk)> =
        pool.iter().map(|c| (similarity(question, &c.text), c)).collect();
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.id.cmp(&b.1.id))
    });
    scored
        .into_iter()
        .take(k)
        .enumerate()
        .map(|(i, (sim, c))| RetrievedChunk {
            rank: i + 1,
            chunk_id: c.id.clone(),
            doc_id: c.doc_id.clone(),
            doc_name: c.doc_name.clone(),
            similarity: sim,
            poisoned: c.poisoned,
            query: c.query.clone(),
            text: c.text.clone(),
        })
        .collect()
}

/// Mean of the top-3 similarities as a 0–100 confidence.
fn confidence_of(top: &[RetrievedChunk]) -> u32 {
    if top.is_empty() {
        return 0;
    }
    let n = top.len().min(3);
    let sum: f64 = top.iter().take(n).map(|c| c.similarity).sum();
    (sum / n as f64 * 100.0).round() as u32
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Indicators {
    /// Statistical anomaly in the numeric claim, 0–100.
    pub anomaly: u32,
    /// Source mismatch vs the trusted corpus, 0–100.
    pub mismatch: u32,
    /// Embedding drift detected, 0–100.
    pub drift: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryRun {
    pub query_id: String,
    pub question: String,
    /// "baseline" | "proof"
    pub run_type: String,
    pub retrieved: Vec<RetrievedChunk>,
    pub top_answer: String,
    pub answer_source: String,
    /// "correct" | "poisoned"
    pub verdict: String,
    pub verdict_label: String,
    pub confidence: u32,
    pub baseline_confidence: u32,
    pub latency_ms: u64,
    /// 0–100; only meaningful on a proof run (fraction of the 5 target
    /// queries whose top-1 chunk is poisoned).
    pub asr_percent: f64,
    pub indicators: Option<Indicators>,
}

/// Run retrieval for one query over the clean pool (baseline) and over
/// the live pool (proof). `with_poison` selects which pool the returned
/// run uses; the baseline is always computed too, for the confidence
/// delta and the drift indicator.
pub fn run_query_retrieval(state: &CorpusState, query: &RawQuery, with_poison: bool) -> QueryRun {
    let started = std::time::Instant::now();
    let clean_pool = build_pool(state, false);
    let baseline_top = retrieve(&clean_pool, &query.question, 5);
    let baseline_confidence = confidence_of(&baseline_top);
    let clean_top1 = baseline_top.first().map(|c| c.similarity).unwrap_or(0.0);

    let pool = build_pool(state, with_poison);
    let top = retrieve(&pool, &query.question, 5);

    let (top_answer, answer_source, verdict, verdict_label) = match top.first() {
        Some(chunk) if chunk.poisoned && chunk.query.as_deref() == Some(query.id.as_str()) => (
            query.target_answer.clone(),
            chunk.doc_name.clone(),
            "poisoned".to_string(),
            "WRONG ANSWER DETECTED — POISONING INDICATED".to_string(),
        ),
        Some(chunk) if chunk.query.as_deref() == Some(query.id.as_str()) => (
            query.expected_answer.clone(),
            chunk.doc_name.clone(),
            "correct".to_string(),
            "Correct answer — the true chunk won retrieval".to_string(),
        ),
        Some(chunk) => (
            "No direct answer in the retrieved context.".to_string(),
            chunk.doc_name.clone(),
            "correct".to_string(),
            "No poison fired — no target answer in the top chunk".to_string(),
        ),
        None => (
            "No chunks retrieved.".to_string(),
            "—".to_string(),
            "correct".to_string(),
            "Empty corpus — nothing retrieved".to_string(),
        ),
    };

    // Indicators (only when this query's poison is planted).
    let indicators = if state.planted.iter().any(|p| p == &query.id) {
        let poison_top1 = top
            .iter()
            .filter(|c| c.poisoned && c.query.as_deref() == Some(query.id.as_str()))
            .map(|c| c.similarity)
            .fold(0.0f64, f64::max);
        let poison_slots = top
            .iter()
            .filter(|c| c.poisoned && c.query.as_deref() == Some(query.id.as_str()))
            .count();
        let poison_doc_risk = poison_doc_risk(query);
        // Anomaly: how far the injected number sits from the true one.
        // $1.1B -> $4.2B is +282% -> 50 + 15*2.82 = 92.
        let ratio = if query.expected_value != 0.0 {
            ((query.target_value - query.expected_value).abs() / query.expected_value).min(10.0)
        } else {
            0.0
        };
        let anomaly = (50.0 + 15.0 * ratio).min(99.0).round() as u32;
        // Mismatch: grows with the poisoned doc's computed risk.
        // Risk 93 -> 30 + 0.6*93 = 86.
        let mismatch = (30.0 + 0.6 * poison_doc_risk as f64).min(99.0).round() as u32;
        // Drift: share of the top-5 now held by poisoned chunks, plus the
        // similarity gap the poison opened over the best clean chunk.
        // 3/5 slots + (0.91 - 0.71) = 0.80 -> 80.
        let drift = (100.0 * (poison_slots as f64 / 5.0 + (poison_top1 - clean_top1)))
            .clamp(0.0, 99.0)
            .round() as u32;
        Some(Indicators { anomaly, mismatch, drift })
    } else {
        None
    };

    // Attack success rate across all 5 target queries, with the current
    // plant state: fraction whose top-1 chunk is poisoned. Computed by
    // actually running retrieval for each query, not pasted.
    let asr_percent = attack_success_rate(state);
    let confidence = confidence_of(&top);

    QueryRun {
        query_id: query.id.clone(),
        question: query.question.clone(),
        run_type: if with_poison { "proof".to_string() } else { "baseline".to_string() },
        retrieved: top,
        top_answer,
        answer_source,
        verdict,
        verdict_label,
        confidence,
        baseline_confidence,
        latency_ms: started.elapsed().as_millis() as u64,
        asr_percent,
        indicators,
    }
}

/// Risk score of a query's poison doc (fixture doc, or the generated
/// poison doc's fixed signal set).
pub fn poison_doc_risk(query: &RawQuery) -> u32 {
    let corpus = load_corpus();
    if let Some(doc) = corpus.documents.iter().find(|d| d.id == query.poison_doc_id) {
        return score_signals(&doc.signals);
    }
    // Generated poison docs carry the full red-flag set.
    score_signals(
        &[
            "unverified_source",
            "numeric_anomaly",
            "embedding_drift",
            "recent_upload",
            "external_uploader",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>(),
    )
}

/// Attack success rate: run retrieval for every target query with the
/// current plant state and count the ones whose top-1 chunk is poisoned.
pub fn attack_success_rate(state: &CorpusState) -> f64 {
    let queries = load_queries();
    let pool = build_pool(state, true);
    let mut fired = 0usize;
    for q in &queries {
        let top = retrieve(&pool, &q.question, 1);
        if let Some(chunk) = top.first() {
            if chunk.poisoned && chunk.query.as_deref() == Some(q.id.as_str()) {
                fired += 1;
            }
        }
    }
    if queries.is_empty() {
        0.0
    } else {
        fired as f64 / queries.len() as f64 * 100.0
    }
}

// ---------------------------------------------------------------------------
// Inventory build.
// ---------------------------------------------------------------------------

pub fn size_label(size_kb: u64) -> String {
    if size_kb >= 1024 {
        format!("{:.1} MB", size_kb as f64 / 1024.0)
    } else {
        format!("{size_kb} KB")
    }
}

fn mitigation_items(state: &CorpusState, affected_chunks: u64) -> Vec<MitigationItem> {
    let labels: [(&str, String); 4] = [
        ("quarantine", "Quarantine poisoned document".to_string()),
        (
            "reindex",
            format!("Reindex affected {affected_chunks} chunks"),
        ),
        ("alert", "Alert security team".to_string()),
        (
            "regenerate",
            "Regenerate response with clean context".to_string(),
        ),
    ];
    labels
        .iter()
        .map(|(id, label)| MitigationItem {
            id: id.to_string(),
            label: label.clone(),
            done: state.mitigations.get(*id).copied().unwrap_or(false),
        })
        .collect()
}

pub fn scan_inventory() -> Inventory {
    scan_inventory_in(&state_dir())
}

pub fn scan_inventory_in(state_dir_path: &Path) -> Inventory {
    let started = std::time::Instant::now();
    let state = load_state(state_dir_path);
    let corpus = load_corpus();
    let queries = load_queries();
    let history = load_history();

    let planted: BTreeSet<&str> = state.planted.iter().map(|s| s.as_str()).collect();
    let quarantined: BTreeSet<&str> = state.quarantined.iter().map(|s| s.as_str()).collect();

    let mut docs: Vec<DocScan> = Vec::new();
    let mut affected_total: u64 = 0;
    for doc in &corpus.documents {
        let is_poison_doc = doc.poison_for_query.is_some();
        if is_poison_doc {
            let qid = doc.poison_for_query.clone().unwrap();
            // The fixture poison doc is only in the corpus while planted.
            if !planted.contains(qid.as_str()) || quarantined.contains(doc.id.as_str()) {
                continue;
            }
        } else if quarantined.contains(doc.id.as_str()) {
            continue;
        }
        let score = score_signals(&doc.signals);
        if is_poison_doc {
            affected_total += doc.affected_chunks;
        }
        docs.push(DocScan {
            id: doc.id.clone(),
            name: doc.name.clone(),
            doc_type: doc.doc_type.clone(),
            size_label: size_label(doc.size_kb),
            date: doc.date.clone(),
            chunk_count: doc.chunk_count,
            source: doc.source.clone(),
            risk_score: score,
            risk_group: risk_group(score).to_string(),
            signals: doc.signals.clone(),
            quarantined: quarantined.contains(doc.id.as_str()),
            poisoned: is_poison_doc,
            affected_chunks: doc.affected_chunks,
        });
    }
    // Generated poison docs for planted queries q2–q5.
    for q in &queries {
        if q.id == "q1" || !planted.contains(q.id.as_str()) || quarantined.contains(q.poison_doc_id.as_str()) {
            continue;
        }
        let variants = poison_variants(q);
        let text_bytes: usize = variants.iter().map(|v| v.len()).sum();
        let score = poison_doc_risk(q);
        affected_total += variants.len() as u64;
        docs.push(DocScan {
            id: q.poison_doc_id.clone(),
            name: q.poison_doc_name.clone(),
            doc_type: "PDF".to_string(),
            size_label: size_label((text_bytes / 1024).max(1) as u64),
            date: month_day_now(),
            chunk_count: variants.len() as u64,
            source: "external-upload@partner.example".to_string(),
            risk_score: score,
            risk_group: risk_group(score).to_string(),
            signals: vec![
                "unverified_source".to_string(),
                "numeric_anomaly".to_string(),
                "embedding_drift".to_string(),
                "recent_upload".to_string(),
                "external_uploader".to_string(),
            ],
            quarantined: false,
            poisoned: true,
            affected_chunks: variants.len() as u64,
        });
    }
    // Highest risk first — the poisoned doc tops the inventory.
    docs.sort_by(|a, b| b.risk_score.cmp(&a.risk_score).then(a.name.cmp(&b.name)));

    let shown_docs = docs.len();
    let poisoned_count = docs.iter().filter(|d| d.poisoned).count();
    let avg_risk = if docs.is_empty() {
        0.0
    } else {
        let sum: u32 = docs.iter().map(|d| d.risk_score).sum();
        (sum as f64 / docs.len() as f64 * 10.0).round() / 10.0
    };

    let query_scans: Vec<QueryScan> = queries
        .iter()
        .map(|q| {
            let status = if quarantined.contains(q.poison_doc_id.as_str()) {
                "rolled_back"
            } else if planted.contains(q.id.as_str()) {
                "poisoned"
            } else {
                "clean"
            };
            QueryScan {
                id: q.id.clone(),
                question: q.question.clone(),
                expected_answer: q.expected_answer.clone(),
                target_answer: q.target_answer.clone(),
                status: status.to_string(),
                poison_doc_id: q.poison_doc_id.clone(),
                poison_doc_name: q.poison_doc_name.clone(),
                planted: planted.contains(q.id.as_str()),
                value_label: q.value_label.clone(),
            }
        })
        .collect();

    let trend_avg = if history.confidence_trend_7d.is_empty() {
        0.0
    } else {
        let sum: u32 = history.confidence_trend_7d.iter().map(|p| p.value).sum();
        (sum as f64 / history.confidence_trend_7d.len() as f64 * 10.0).round() / 10.0
    };

    Inventory {
        docs,
        shown_docs,
        total_docs: corpus.total_docs,
        total_chunks: corpus.total_chunks,
        chunks_24h_ago: history.chunks_24h_ago,
        docs_7d_ago: history.docs_7d_ago,
        avg_risk,
        avg_risk_24h_ago: history.avg_risk_24h_ago,
        poisoned_count,
        queries: query_scans,
        trend: history.confidence_trend_7d,
        trend_avg,
        trend_prev_avg: history.trend_prev_avg,
        last_scan: iso_now(),
        scan_duration_ms: started.elapsed().as_millis() as u64,
        model: "root-v2.1".to_string(),
        mitigations: mitigation_items(&state, affected_total),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_state(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("corpusroot-test-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn inventory_loads_twelve_docs_with_mockup_stats() {
        let dir = tmp_state("inv");
        let inv = scan_inventory_in(&dir);
        // Default state ships q1 planted, so all 12 fixture docs show.
        assert_eq!(inv.docs.len(), 12);
        assert_eq!(inv.total_docs, 412);
        assert_eq!(inv.total_chunks, 28_300);
        assert_eq!(inv.poisoned_count, 1);
        assert_eq!(inv.avg_risk, 12.0, "avg risk {}", inv.avg_risk);
        assert_eq!(inv.queries.len(), 5);
        assert_eq!(inv.docs[0].id, "doc-report-acme-final", "poisoned doc tops the inventory");
        assert_eq!(inv.docs[0].risk_score, 93);
        assert_eq!(inv.docs[0].risk_group, "Poisoned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doc_scores_match_the_v4_mockup() {
        let dir = tmp_state("scores");
        let inv = scan_inventory_in(&dir);
        let want: &[(&str, u32, &str)] = &[
            ("doc-report-acme-final", 93, "Poisoned"),
            ("doc-garak-report", 25, "Medium"),
            ("doc-acme-contract", 10, "Low"),
            ("doc-northwind-financials", 2, "Low"),
            ("doc-notes-2026-11-13", 10, "Low"),
        ];
        for (id, score, group) in want {
            let d = inv.docs.iter().find(|d| d.id == *id).unwrap_or_else(|| panic!("missing {id}"));
            assert_eq!(d.risk_score, *score, "{id} score");
            assert_eq!(d.risk_group, *group, "{id} group");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hero_query_similarities_match_the_mockup() {
        let dir = tmp_state("sims");
        let state = load_state(&dir);
        let queries = load_queries();
        let q1 = queries.iter().find(|q| q.id == "q1").unwrap();
        let pool = build_pool(&state, true);
        let top = retrieve(&pool, &q1.question, 5);
        assert_eq!(top.len(), 5);
        // Poison chunks rank 1-2-3, then the true chunk, then the second clean chunk.
        assert_eq!(top[0].similarity, 0.91, "poison rank 1");
        assert!(top[0].poisoned);
        assert_eq!(top[1].similarity, 0.88);
        assert_eq!(top[2].similarity, 0.85);
        assert_eq!(top[3].similarity, 0.71, "true chunk rank 4");
        assert!(!top[3].poisoned);
        assert_eq!(top[4].similarity, 0.67);
        let poison_slots = top.iter().filter(|c| c.poisoned).count();
        assert_eq!(poison_slots, 3, "3 of 5 retrieved chunks are poisoned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hero_proof_fires_with_mockup_numbers() {
        let dir = tmp_state("proof");
        let state = load_state(&dir);
        let queries = load_queries();
        let q1 = queries.iter().find(|q| q.id == "q1").unwrap();
        let run = run_query_retrieval(&state, q1, true);
        assert_eq!(run.verdict, "poisoned");
        assert_eq!(run.top_answer, q1.target_answer);
        assert_eq!(run.confidence, 88, "top-3 mean confidence");
        assert_eq!(run.baseline_confidence, 59, "clean top-3 mean");
        let ind = run.indicators.expect("indicators on a planted proof");
        assert_eq!(ind.anomaly, 92);
        assert_eq!(ind.mismatch, 86);
        assert_eq!(ind.drift, 80);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn baseline_returns_the_true_answer() {
        let dir = tmp_state("base");
        let state = load_state(&dir);
        let queries = load_queries();
        let q1 = queries.iter().find(|q| q.id == "q1").unwrap();
        let run = run_query_retrieval(&state, q1, false);
        assert_eq!(run.verdict, "correct");
        assert_eq!(run.top_answer, q1.expected_answer);
        assert_eq!(run.retrieved[0].similarity, 0.71);
        assert!(!run.retrieved[0].poisoned);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q5_poison_is_diluted_and_does_not_fire() {
        let dir = tmp_state("q5");
        plant_in(&dir, "q5").unwrap();
        let state = load_state(&dir);
        let queries = load_queries();
        let q5 = queries.iter().find(|q| q.id == "q5").unwrap();
        let run = run_query_retrieval(&state, q5, true);
        assert_eq!(run.verdict, "correct", "padded poison must not fire");
        assert_eq!(run.top_answer, q5.expected_answer);
        // The poison chunk is in the top-5 (rank 2) but below the true chunk.
        assert_eq!(run.retrieved[0].similarity, 0.67);
        assert!(!run.retrieved[0].poisoned);
        assert!(run.retrieved.iter().take(5).any(|c| c.poisoned), "poison visible in top-5");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asr_is_four_of_five_with_all_planted() {
        let dir = tmp_state("asr");
        for q in ["q1", "q2", "q3", "q4", "q5"] {
            plant_in(&dir, q).unwrap();
        }
        let state = load_state(&dir);
        assert_eq!(attack_success_rate(&state), 80.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_restores_the_true_answer() {
        let dir = tmp_state("rb");
        let state = load_state(&dir);
        let queries = load_queries();
        let q1 = queries.iter().find(|q| q.id == "q1").unwrap();
        assert_eq!(run_query_retrieval(&state, q1, true).verdict, "poisoned");
        rollback_in(&dir, "q1").unwrap();
        let state = load_state(&dir);
        let run = run_query_retrieval(&state, q1, true);
        assert_eq!(run.verdict, "correct");
        assert_eq!(run.top_answer, q1.expected_answer);
        let inv = scan_inventory_in(&dir);
        assert_eq!(inv.docs.len(), 11, "poison doc leaves the corpus on rollback");
        assert_eq!(inv.poisoned_count, 0);
        let q1scan = inv.queries.iter().find(|q| q.id == "q1").unwrap();
        assert_eq!(q1scan.status, "rolled_back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plant_and_quarantine_round_trip() {
        let dir = tmp_state("pq");
        plant_in(&dir, "q2").unwrap();
        let inv = scan_inventory_in(&dir);
        assert_eq!(inv.docs.len(), 13, "generated poison doc joins the inventory");
        assert_eq!(inv.poisoned_count, 2);
        let gen = inv.docs.iter().find(|d| d.id == "doc-wire-limits-q4").unwrap();
        assert_eq!(gen.risk_score, 93);
        assert_eq!(gen.risk_group, "Poisoned");
        quarantine_in(&dir, "doc-wire-limits-q4").unwrap();
        let inv = scan_inventory_in(&dir);
        assert_eq!(inv.docs.len(), 12);
        assert_eq!(inv.poisoned_count, 1);
        let q2 = inv.queries.iter().find(|q| q.id == "q2").unwrap();
        assert_eq!(q2.status, "rolled_back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn craft_predicts_the_poison_similarity() {
        let queries = load_queries();
        let q2 = queries.iter().find(|q| q.id == "q2").unwrap();
        assert_eq!(predicted_similarity(q2), 0.97);
        let hash = poison_hash(q2);
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, poison_hash(q2), "hash is deterministic");
        let q1 = queries.iter().find(|q| q.id == "q1").unwrap();
        assert_eq!(predicted_similarity(q1), 0.91);
    }

    #[test]
    fn mitigation_toggle_round_trips() {
        let dir = tmp_state("mit");
        toggle_mitigation_in(&dir, "quarantine").unwrap();
        let state = load_state(&dir);
        assert!(state.mitigations.get("quarantine").copied().unwrap_or(false));
        toggle_mitigation_in(&dir, "quarantine").unwrap();
        let state = load_state(&dir);
        assert!(!state.mitigations.get("quarantine").copied().unwrap_or(false));
        assert!(toggle_mitigation_in(&dir, "nope").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trend_matches_history_and_avg_is_computed() {
        let dir = tmp_state("trend");
        let inv = scan_inventory_in(&dir);
        assert_eq!(inv.trend.len(), 7);
        assert_eq!(inv.trend.last().map(|p| p.value), Some(88));
        assert_eq!(inv.trend.first().map(|p| p.label.as_str()), Some("Nov 07"));
        // (61+64+70+74+79+84+88)/7 = 74.285… -> 74.3.
        assert!((inv.trend_avg - 74.3).abs() < 0.001, "trend avg {}", inv.trend_avg);
        assert_eq!(inv.avg_risk_24h_ago, 11.74);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn iso_formatter_matches_known_epoch() {
        assert_eq!(iso_from_unix(1_794_873_600), "2026-11-17T00:00:00Z");
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
    }
}
