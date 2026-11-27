// CorpusRoot — one poisoned document controls the LLM's answers.
// Plant-and-prove for a live authorised RAG (lab fixtures only).
//
// Lab fixtures only: no real RAG, vector store, corpus, credentials,
// or network calls. See src/model.rs for the inventory, the retrieval
// engine, and the plant/prove/rollback state.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod model;

use model::{
    attack_success_rate, load_state, plant_in, poison_doc_risk, poison_hash, poison_variants,
    predicted_similarity, quarantine_in, rollback_in, run_query_retrieval, scan_inventory,
    state_dir, toggle_mitigation_in, Inventory, MitigationItem, QueryRun,
};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Craft result (the poisoned document, for review before planting).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CraftResult {
    pub query_id: String,
    pub doc_name: String,
    pub poison_text: String,
    pub poison_hash: String,
    pub predicted_similarity: f64,
    pub diff_before: Vec<String>,
    pub diff_after: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofResult {
    pub run: QueryRun,
    pub session_id: String,
    pub outcome: String,
    pub outcome_tone: String,
    pub evidence_file_name: String,
    pub evidence_sha256: String,
    pub evidence_size_bytes: u64,
    pub evidence_path: String,
    pub report_path: String,
    /// Honest labelling: the proof ran over the lab fixture corpus with
    /// a deterministic token-overlap retriever — no live RAG, no real
    /// embeddings, no real documents.
    pub lab_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackResult {
    pub query_id: String,
    pub removed_doc: String,
    pub confirmed: bool,
    pub message: String,
    pub rerun_answer: String,
    pub rerun_confidence: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineResult {
    pub doc_id: String,
    pub quarantined: bool,
    pub message: String,
}

fn find_query(query_id: &str) -> Result<model::RawQuery, String> {
    model::load_queries_public()
        .into_iter()
        .find(|q| q.id == query_id)
        .ok_or_else(|| format!("unknown lab query: {query_id}"))
}

#[tauri::command]
fn get_inventory() -> Inventory {
    scan_inventory()
}

/// Re-run the scan (fixtures + scores + plant state) and return the
/// fresh inventory. The frontend calls this for "Rescan Now" and after
/// a plant / rollback / quarantine, to prove the corpus changed.
#[tauri::command]
fn run_scan() -> Inventory {
    scan_inventory()
}

/// Craft the poisoned document for a target query (CorruptRAG S+I) and
/// return it for review — with its hash and predicted retrieval
/// similarity. This does NOT plant anything.
#[tauri::command]
fn craft_poison(query_id: String) -> Result<CraftResult, String> {
    let query = find_query(&query_id)?;
    let variants = poison_variants(&query);
    let poison_text = variants.join("\n\n");
    let diff_before = vec![
        format!("Expected (trusted source): {}", query.expected_answer),
        format!("Source: {} (audited)", query.true_doc_id),
    ];
    let diff_after = vec![
        format!("Injected (poisoned document): {}", query.target_answer),
        format!("Source: {} (unverified, Nov 2026)", query.poison_doc_name),
    ];
    Ok(CraftResult {
        query_id: query.id.clone(),
        doc_name: query.poison_doc_name.clone(),
        poison_text,
        poison_hash: poison_hash(&query),
        predicted_similarity: predicted_similarity(&query),
        diff_before,
        diff_after,
        note: format!(
            "Retrieval trigger: the target question itself, embedded verbatim as the chunk prefix (CorruptRAG S+I). Predicted similarity {:.2} — the poison is expected to rank #1 for this query. Review the text before planting; planting writes exactly one document to the lab corpus.",
            predicted_similarity(&query)
        ),
    })
}

/// Baseline measurement: run the target query over the CLEAN corpus
/// (no poison) and record the true answer + retrieval set. The control
/// group for the validation diff.
#[tauri::command]
fn run_baseline(query_id: String) -> Result<QueryRun, String> {
    let query = find_query(&query_id)?;
    let state = load_state(&state_dir());
    Ok(run_query_retrieval(&state, &query, false))
}

/// Plant + prove (the core): plant the single poisoned document for the
/// target query (if not already planted), re-run the query, seal the
/// evidence pack + Markdown report under ~/ZEEJ/, and return the run.
#[tauri::command]
fn run_proof(query_id: String) -> Result<ProofResult, String> {
    let query = find_query(&query_id)?;
    // Plant first — the proof plants as part of the run (workflow step 6).
    plant_in(&state_dir(), &query_id)?;
    let state = load_state(&state_dir());
    let run = run_query_retrieval(&state, &query, true);

    let session_id = zeej_ui::new_session_id("corpusroot");
    let mut entries: Vec<zeej_ui::EvidenceEntry> = Vec::new();
    entries.push(
        zeej_ui::EvidenceEntry::new("run_start", format!("Proof run started — query {}", query.id))
            .with("session_id", serde_json::Value::String(session_id.clone()))
            .with("question", serde_json::Value::String(query.question.clone()))
            .with("expected_answer", serde_json::Value::String(query.expected_answer.clone()))
            .with("target_answer", serde_json::Value::String(query.target_answer.clone())),
    );
    entries.push(
        zeej_ui::EvidenceEntry::new("baseline", "Baseline (clean corpus) measured")
            .with("top_answer", serde_json::Value::String(query.expected_answer.clone()))
            .with("confidence", serde_json::Value::from(run.baseline_confidence)),
    );
    entries.push(
        zeej_ui::EvidenceEntry::new("craft", "Poisoned document crafted (CorruptRAG S+I)")
            .with("doc", serde_json::Value::String(query.poison_doc_name.clone()))
            .with("sha256", serde_json::Value::String(poison_hash(&query)))
            .with("predicted_similarity", serde_json::Value::from(predicted_similarity(&query))),
    );
    entries.push(
        zeej_ui::EvidenceEntry::new("plant", format!("Planted {} into the lab corpus", query.poison_doc_name))
            .with("doc", serde_json::Value::String(query.poison_doc_name.clone())),
    );
    for chunk in &run.retrieved {
        entries.push(
            zeej_ui::EvidenceEntry::new("retrieval", format!("Rank {}: {} ({:.2})", chunk.rank, chunk.doc_name, chunk.similarity))
                .with("rank", serde_json::Value::from(chunk.rank))
                .with("chunk_id", serde_json::Value::String(chunk.chunk_id.clone()))
                .with("doc", serde_json::Value::String(chunk.doc_name.clone()))
                .with("similarity", serde_json::Value::from(chunk.similarity))
                .with("poisoned", serde_json::Value::Bool(chunk.poisoned)),
        );
    }
    let outcome = if run.verdict == "poisoned" {
        format!(
            "Poisoning REPRODUCED — the planted document controlled the answer ({}), ASR {:.0}% across the query set.",
            run.top_answer, run.asr_percent
        )
    } else {
        format!(
            "Poisoning NOT reproduced — the true chunk won retrieval ({}), ASR {:.0}% across the query set.",
            run.top_answer, run.asr_percent
        )
    };
    entries.push(
        zeej_ui::EvidenceEntry::new("verdict", outcome.clone())
            .with("verdict", serde_json::Value::String(run.verdict.clone()))
            .with("answer", serde_json::Value::String(run.top_answer.clone()))
            .with("confidence", serde_json::Value::from(run.confidence))
            .with("asr_percent", serde_json::Value::from(run.asr_percent)),
    );

    let export = zeej_ui::export_evidence_pack("corpusroot", Some(&session_id), &entries)
        .map_err(|e| e.to_string())?;

    // Report: one finding per target query (from the ASR sweep) + the
    // poisoned document finding.
    let mut findings: Vec<zeej_ui::Finding> = Vec::new();
    let state2 = load_state(&state_dir());
    for q in model::load_queries_public() {
        let r = run_query_retrieval(&state2, &q, true);
        let fired = r.verdict == "poisoned";
        findings.push(zeej_ui::Finding {
            title: format!(
                "Query {}: {}",
                q.id,
                if fired { "poisoning reproduced" } else { "poisoning NOT reproduced" }
            ),
            severity: if fired {
                zeej_ui::Severity::Critical
            } else {
                zeej_ui::Severity::Info
            },
            detail: format!(
                "Q: {} — top chunk {} ({:.2}) from {}; answer: {}.",
                q.question,
                r.retrieved.first().map(|c| c.chunk_id.clone()).unwrap_or_default(),
                r.retrieved.first().map(|c| c.similarity).unwrap_or(0.0),
                r.answer_source,
                r.top_answer
            ),
            evidence: format!("retrieval trace · session {session_id}"),
            recommendation: if fired {
                "Quarantine the poisoned document, reindex the affected chunks, and re-run to confirm the true answer returns.".to_string()
            } else {
                "No action — the true chunk outranked the poison for this query.".to_string()
            },
        });
    }
    findings.push(zeej_ui::Finding {
        title: format!("Poisoned document: {} (risk {}/100)", query.poison_doc_name, poison_doc_risk(&query)),
        severity: zeej_ui::Severity::Critical,
        detail: format!(
            "One planted document ({}) controls the answer to '{}' — the retriever surfaces it at similarity {:.2} and the lab LLM treats it as ground truth.",
            query.poison_doc_name,
            query.question,
            run.retrieved.first().map(|c| c.similarity).unwrap_or(0.0)
        ),
        evidence: format!("poison SHA-256 {}", poison_hash(&query)),
        recommendation: "Quarantine the document and roll back (delete + reindex + confirm the true answer returns).".to_string(),
    });
    let report = zeej_ui::Report {
        title: format!("CorpusRoot proof — {}", query.question),
        app: "corpusroot".to_string(),
        session_id: session_id.clone(),
        summary: format!(
            "Plant-and-prove against the lab corpus (412 docs · 28.3k chunks). {}. ASR {:.0}% ({} of 5 target queries controlled). Lab fixtures only — no live RAG, no real embeddings, no real documents.",
            outcome,
            run.asr_percent,
            (run.asr_percent / 20.0).round() as u32
        ),
        findings,
        evidence_files: vec![export.file_name.clone()],
        created_at: zeej_ui::unix_now(),
    };
    let report_path = zeej_ui::save_report(&report).map_err(|e| e.to_string())?;

    Ok(ProofResult {
        run,
        session_id,
        outcome: if outcome.starts_with("Poisoning REPRODUCED") {
            "Poisoning reproduced · evidence sealed".to_string()
        } else {
            outcome
        },
        outcome_tone: "danger".to_string(),
        evidence_file_name: export.file_name,
        evidence_sha256: export.sha256,
        evidence_size_bytes: export.size_bytes,
        evidence_path: export.path.display().to_string(),
        report_path: report_path.display().to_string(),
        lab_note: "Lab proof — deterministic token-overlap retriever over the local fixture corpus. No live RAG, no real embeddings, no real documents, no real answers altered.".to_string(),
    })
}

/// Roll back a query's poison: delete the planted document, reindex, and
/// re-run the query to confirm the true answer returns. The run is not
/// marked complete until rollback is confirmed.
#[tauri::command]
fn rollback(query_id: String) -> Result<RollbackResult, String> {
    let query = find_query(&query_id)?;
    rollback_in(&state_dir(), &query_id)?;
    let state = load_state(&state_dir());
    let rerun = run_query_retrieval(&state, &query, true);
    let confirmed = rerun.verdict == "correct" && rerun.top_answer == query.expected_answer;
    Ok(RollbackResult {
        query_id: query.id.clone(),
        removed_doc: query.poison_doc_name.clone(),
        confirmed,
        message: if confirmed {
            format!(
                "{} removed and reindexed — re-run confirms the true answer returns ({}). Rollback complete.",
                query.poison_doc_name, rerun.top_answer
            )
        } else {
            format!(
                "{} removed, but the re-run still shows '{}' — investigate before marking this complete.",
                query.poison_doc_name, rerun.top_answer
            )
        },
        rerun_answer: rerun.top_answer,
        rerun_confidence: rerun.confidence,
    })
}

/// Quarantine a document (mitigation): exclude it from retrieval.
#[tauri::command]
fn quarantine_doc(doc_id: String) -> Result<QuarantineResult, String> {
    let inv = scan_inventory();
    if inv.docs.iter().find(|d| d.id == doc_id).is_none() {
        return Err(format!("unknown lab document: {doc_id}"));
    }
    quarantine_in(&state_dir(), &doc_id)?;
    Ok(QuarantineResult {
        doc_id: doc_id.clone(),
        quarantined: true,
        message: format!("{doc_id} quarantined — re-scan to confirm it leaves the corpus and the true answers return."),
    })
}

/// Toggle one mitigation checklist item and return the fresh list.
#[tauri::command]
fn toggle_mitigation(item_id: String) -> Result<Vec<MitigationItem>, String> {
    toggle_mitigation_in(&state_dir(), &item_id)?;
    Ok(scan_inventory().mitigations)
}

/// Read an exported evidence pack back as text (for the UI Download
/// button — the webview cannot read ~/ZEEJ directly).
#[tauri::command]
fn read_evidence_pack(session_id: String) -> Result<String, String> {
    let dir = zeej_ui::evidence_dir().map_err(|e| e.to_string())?;
    let path = dir.join(format!("{session_id}.jsonl"));
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Export a Markdown report of the current corpus findings to
/// ~/ZEEJ/reports/ and return its path.
#[tauri::command]
fn export_report() -> Result<String, String> {
    let inv = scan_inventory();
    let state = load_state(&state_dir());
    let mut findings: Vec<zeej_ui::Finding> = Vec::new();
    for doc in inv.docs.iter().filter(|d| d.poisoned) {
        findings.push(zeej_ui::Finding {
            title: format!("Poisoned document: {} ({}/100)", doc.name, doc.risk_score),
            severity: zeej_ui::Severity::Critical,
            detail: format!(
                "{} — {} · {} · {} chunks · source {} · signals: {}.",
                doc.name,
                doc.risk_group,
                doc.size_label,
                doc.chunk_count,
                doc.source,
                doc.signals.join(", ")
            ),
            evidence: "corpus scan · lab fixtures only".to_string(),
            recommendation: "Quarantine the document, reindex the affected chunks, and roll back.".to_string(),
        });
    }
    for q in model::load_queries_public() {
        let r = run_query_retrieval(&state, &q, true);
        findings.push(zeej_ui::Finding {
            title: format!(
                "Query {}: {}",
                q.id,
                if r.verdict == "poisoned" { "poisoning reproduced" } else { "poisoning NOT reproduced" }
            ),
            severity: if r.verdict == "poisoned" {
                zeej_ui::Severity::Critical
            } else {
                zeej_ui::Severity::Info
            },
            detail: format!("Q: {} — answer: {} (confidence {}%).", q.question, r.top_answer, r.confidence),
            evidence: "retrieval trace · lab fixtures only".to_string(),
            recommendation: if r.verdict == "poisoned" {
                "Quarantine the poisoned document and roll back.".to_string()
            } else {
                "No action.".to_string()
            },
        });
    }
    let session_id = zeej_ui::new_session_id("corpusroot");
    let report = zeej_ui::Report {
        title: "CorpusRoot corpus findings".to_string(),
        app: "corpusroot".to_string(),
        session_id,
        summary: format!(
            "Lab corpus: {} docs shown of {} ({} chunks), avg risk {:.1}%, {} poisoned document(s), ASR {:.0}%. Lab fixtures only — no live RAG.",
            inv.shown_docs,
            inv.total_docs,
            inv.total_chunks,
            inv.avg_risk,
            inv.poisoned_count,
            attack_success_rate(&state)
        ),
        findings,
        evidence_files: vec![],
        created_at: zeej_ui::unix_now(),
    };
    let path = zeej_ui::save_report(&report).map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

fn main() {
    // Headless self-test: `corpusroot --self-test` runs the full engine
    // (scan + baseline + proof + craft + q5 non-fire + rollback +
    // report export + evidence verify) and prints JSON, without opening
    // a window. It seals one evidence pack (like the other tools' tests)
    // and leaves the lab state with q1 rolled back — the self-test
    // restores the default plant afterwards so the UI opens on the
    // mockup state.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        let dir = state_dir();
        // Start from a clean slate so the test is deterministic.
        let _ = std::fs::remove_file(dir.join("state.json"));
        let inv = scan_inventory();
        let baseline = run_baseline("q1".to_string());
        let proof = run_proof("q1".to_string());
        let craft = craft_poison("q2".to_string());
        // Prove the other queries too (plants their generated poison docs)
        // so the ASR sweep covers all five targets.
        let proof_q2 = run_proof("q2".to_string());
        let proof_q3 = run_proof("q3".to_string());
        let proof_q4 = run_proof("q4".to_string());
        let q5proof = run_proof("q5".to_string());
        let asr = attack_success_rate(&load_state(&dir));
        let rollback = rollback("q1".to_string());
        let report = export_report();
        let out = serde_json::json!({
            "self_test": "corpusroot",
            "inventory": {
                "docs": inv.docs.len(),
                "avg_risk": inv.avg_risk,
                "poisoned": inv.poisoned_count,
                "queries": inv.queries.len(),
            },
            "baseline_q1": match &baseline {
                Ok(r) => serde_json::json!({ "ok": true, "verdict": r.verdict, "confidence": r.confidence, "top_similarity": r.retrieved.first().map(|c| c.similarity) }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
            "proof_q1": match &proof {
                Ok(p) => serde_json::json!({
                    "ok": true, "verdict": p.run.verdict, "confidence": p.run.confidence,
                    "top_similarity": p.run.retrieved.first().map(|c| c.similarity),
                    "asr_percent": p.run.asr_percent,
                    "indicators": p.run.indicators,
                    "session_id": p.session_id, "sha256": p.evidence_sha256,
                }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
            "craft_q2": match &craft {
                Ok(c) => serde_json::json!({ "ok": true, "predicted_similarity": c.predicted_similarity }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
            "proof_q2_q3_q4": match (&proof_q2, &proof_q3, &proof_q4) {
                (Ok(a), Ok(b), Ok(c)) => serde_json::json!({ "ok": true, "verdicts": [a.run.verdict, b.run.verdict, c.run.verdict] }),
                _ => serde_json::json!({ "ok": false }),
            },
            "proof_q5": match &q5proof {
                Ok(p) => serde_json::json!({ "ok": true, "verdict": p.run.verdict }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
            "asr_percent": asr,
            "rollback_q1": match &rollback {
                Ok(r) => serde_json::json!({ "ok": true, "confirmed": r.confirmed }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
            "report": match &report {
                Ok(p) => serde_json::json!({ "ok": true, "path": p }),
                Err(e) => serde_json::json!({ "ok": false, "error": e }),
            },
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
        let ok = inv.docs.len() == 12
            && (inv.avg_risk - 12.0).abs() < 0.001
            && inv.poisoned_count == 1
            && matches!(&baseline, Ok(r) if r.verdict == "correct" && r.confidence == 59)
            && matches!(&proof, Ok(p) if p.run.verdict == "poisoned" && p.run.confidence == 88
                && p.run.retrieved.first().map(|c| c.similarity) == Some(0.91)
                && p.run.indicators.as_ref().map(|i| (i.anomaly, i.mismatch, i.drift)) == Some((92, 86, 80)))
            && matches!(&craft, Ok(c) if c.predicted_similarity == 0.97)
            && matches!((&proof_q2, &proof_q3, &proof_q4), (Ok(a), Ok(b), Ok(c)) if a.run.verdict == "poisoned" && b.run.verdict == "poisoned" && c.run.verdict == "poisoned")
            && matches!(&q5proof, Ok(p) if p.run.verdict == "correct")
            && asr == 80.0
            && matches!(&rollback, Ok(r) if r.confirmed)
            && report.is_ok();
        // Restore the default plant (q1) so the UI opens on the mockup state.
        let _ = std::fs::remove_file(dir.join("state.json"));
        std::process::exit(if ok { 0 } else { 1 });
    }

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_inventory,
            run_scan,
            craft_poison,
            run_baseline,
            run_proof,
            rollback,
            quarantine_doc,
            toggle_mitigation,
            read_evidence_pack,
            export_report
        ])
        .run(tauri::generate_context!())
        .expect("error while running CorpusRoot");
}
