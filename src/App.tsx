import { useEffect, useMemo, useState } from "react";
import {
  AppShell,
  Button,
  Card,
  Checklist,
  DiffView,
  EmptyState,
  EvidencePanel,
  FilterChips,
  KpiCard,
  PadlockMark,
  SearchBar,
  SkeletonCard,
  StatusPill,
  StyledChart,
  ToastStack,
  TraceView,
  TrendBadge,
  DataRow,
  compactNumber,
  toggleChip,
  useToasts,
} from "@zeej/ui";
import {
  craftPoison,
  exportReport,
  getInventory,
  pctChange,
  quarantineDoc,
  readEvidencePack,
  rollback,
  runBaseline,
  runProof,
  runScan,
  sizeLabel,
  toggleMitigation,
  type CraftResult,
  type Inventory,
  type ProofResult,
  type QueryRun,
} from "./api";
import "./styles.css";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const TYPE_CHIPS = [
  { id: "all", label: "All types" },
  { id: "PDF", label: "PDF" },
  { id: "XLSX", label: "XLSX" },
  { id: "JSON", label: "JSON" },
  { id: "MD", label: "MD" },
];

const RISK_CHIPS = [
  { id: "all", label: "All risks" },
  { id: "Poisoned", label: "Poisoned" },
  { id: "Medium", label: "Medium" },
  { id: "Low", label: "Low" },
];

function groupTone(group: string): "critical" | "high" | "medium" | "low" {
  if (group === "Poisoned") return "critical";
  if (group === "High") return "high";
  if (group === "Medium") return "medium";
  return "low";
}

function groupLabel(group: string): string {
  if (group === "Poisoned") return "POISONED";
  if (group === "High") return "HIGH RISK";
  if (group === "Medium") return "MEDIUM RISK";
  return "LOW RISK";
}

function statusTone(status: string): "poisoned" | "clean" | "offline" {
  if (status === "poisoned") return "poisoned";
  if (status === "rolled_back") return "offline";
  return "clean";
}

function statusLabel(status: string): string {
  if (status === "poisoned") return "POISONED";
  if (status === "rolled_back") return "ROLLED BACK";
  return "CLEAN";
}

/** "2026-11-17T13:45:02Z" -> "Nov 17, 13:45" for the trace header. */
function shortTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  const hh = String(d.getUTCHours()).padStart(2, "0");
  const mm = String(d.getUTCMinutes()).padStart(2, "0");
  return `${months[d.getUTCMonth()]} ${d.getUTCDate()}, ${hh}:${mm}`;
}

export default function App() {
  const [inventory, setInventory] = useState<Inventory | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [typeFilters, setTypeFilters] = useState<string[]>(["all"]);
  const [riskFilters, setRiskFilters] = useState<string[]>(["all"]);
  const [selectedDocId, setSelectedDocId] = useState("doc-report-acme-final");
  const [selectedQueryId, setSelectedQueryId] = useState("q1");
  const [baseline, setBaseline] = useState<QueryRun | null>(null);
  const [proof, setProof] = useState<ProofResult | null>(null);
  const [craft, setCraft] = useState<CraftResult | null>(null);
  const [crafting, setCrafting] = useState(false);
  const [proving, setProving] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [quarantining, setQuarantining] = useState(false);
  const [regenerating, setRegenerating] = useState(false);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const { toasts, push, dismiss } = useToasts();

  // ROUND 14: the initial load used to chain getInventory() -> runProof()
  // in one promise, so ANY failure in the auto-run proof (e.g. evidence
  // sealing failing when the guest's RAM-backed overlay is full) replaced
  // the whole UI with the error card — the corpus was lost even though
  // the inventory had loaded fine. Now only a getInventory() failure
  // blanks the UI; an auto-run failure is a toast and the corpus stays up
  // (the trace/evidence cards show their empty states). A 30s timeout
  // also bounds the load: if the backend never answers, the user gets an
  // error card with Retry instead of a skeleton forever.
  useEffect(() => {
    let cancelled = false;
    const timeout = new Promise<never>((_, reject) =>
      setTimeout(
        () => reject(new Error("Timed out loading the lab corpus (30s) — the backend did not answer.")),
        30000,
      ),
    );
    Promise.race([getInventory(), timeout])
      .then((inv) => {
        if (cancelled) return;
        setInventory(inv);
        // Auto-run the proof for the hero query so the screen opens with
        // the full trace + wrong answer, exactly like the v4 mockup.
        runProof("q1")
          .then((pf) => {
            if (!cancelled) setProof(pf);
          })
          .catch((e) => {
            if (!cancelled) push("error", `Proof failed: ${String(e)} — corpus shown without the proof run.`);
          });
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [loadAttempt]);

  const selectedQuery = useMemo(
    () => inventory?.queries.find((q) => q.id === selectedQueryId),
    [inventory, selectedQueryId],
  );

  const selectedDoc = useMemo(
    () => inventory?.docs.find((d) => d.id === selectedDocId),
    [inventory, selectedDocId],
  );

  const visibleDocs = useMemo(() => {
    if (!inventory) return [];
    const q = query.trim().toLowerCase();
    return inventory.docs.filter((d) => {
      if (q && !`${d.name} ${d.source} ${d.docType}`.toLowerCase().includes(q)) return false;
      if (!typeFilters.includes("all") && !typeFilters.includes(d.docType)) return false;
      if (!riskFilters.includes("all") && !riskFilters.includes(d.riskGroup)) return false;
      return true;
    });
  }, [inventory, query, typeFilters, riskFilters]);

  async function refreshInventory() {
    const inv = await runScan();
    setInventory(inv);
    return inv;
  }

  async function onScanNow() {
    setScanning(true);
    try {
      const inv = await refreshInventory();
      const pf = await runProof(selectedQueryId);
      setProof(pf);
      setBaseline(null);
      push(
        "success",
        `Scan complete — ${inv.shownDocs} of ${inv.totalDocs} documents, ${inv.poisonedCount} poisoned item(s), avg risk ${inv.avgRisk}%.`,
      );
    } catch (e) {
      push("error", `Scan failed: ${String(e)}`);
    } finally {
      setScanning(false);
    }
  }

  async function onProve(queryId: string) {
    setSelectedQueryId(queryId);
    setProving(true);
    try {
      const pf = await runProof(queryId);
      setProof(pf);
      setCraft(null);
      push(
        pf.run.verdict === "poisoned"
          ? "error"
          : "success",
        pf.run.verdict === "poisoned"
          ? `Poisoning reproduced — the planted document controlled the answer (ASR ${pf.run.asrPercent.toFixed(0)}%).`
          : "Poisoning NOT reproduced — the true chunk won retrieval for this query.",
      );
    } catch (e) {
      push("error", `Proof failed: ${String(e)}`);
    } finally {
      setProving(false);
    }
  }

  async function onRunBaseline(queryId: string) {
    setSelectedQueryId(queryId);
    try {
      const run = await runBaseline(queryId);
      setBaseline(run);
      push("success", `Baseline (clean corpus): ${run.topAnswer} · confidence ${run.confidence}%.`);
    } catch (e) {
      push("error", `Baseline failed: ${String(e)}`);
    }
  }

  async function onCraft(queryId: string) {
    setSelectedQueryId(queryId);
    setCrafting(true);
    try {
      const c = await craftPoison(queryId);
      setCraft(c);
      push("info", `Poison crafted for ${queryId} — predicted similarity ${c.predictedSimilarity.toFixed(2)}. Review it before planting.`);
    } catch (e) {
      push("error", `Craft failed: ${String(e)}`);
    } finally {
      setCrafting(false);
    }
  }

  async function onQuarantine() {
    const docId = selectedDoc?.poisoned ? selectedDoc.id : selectedQuery?.poisonDocId;
    if (!docId) return;
    setQuarantining(true);
    try {
      const result = await quarantineDoc(docId);
      await refreshInventory();
      setProof(null);
      push("success", result.message);
    } catch (e) {
      push("error", `Quarantine failed: ${String(e)}`);
    } finally {
      setQuarantining(false);
    }
  }

  async function onRegenerate() {
    if (!selectedQuery) return;
    setRegenerating(true);
    try {
      const result = await rollback(selectedQuery.id);
      await refreshInventory();
      const clean = await runBaseline(selectedQuery.id);
      setBaseline(clean);
      setProof(null);
      push(
        result.confirmed ? "success" : "info",
        result.message,
      );
    } catch (e) {
      push("error", `Regenerate failed: ${String(e)}`);
    } finally {
      setRegenerating(false);
    }
  }

  async function onToggleMitigation(itemId: string) {
    try {
      const items = await toggleMitigation(itemId);
      setInventory((inv) => (inv ? { ...inv, mitigations: items } : inv));
    } catch (e) {
      push("error", `Mitigation toggle failed: ${String(e)}`);
    }
  }

  async function onExportReport() {
    try {
      const path = await exportReport();
      push("success", `Report exported — ${path}`);
    } catch (e) {
      push("error", `Export failed: ${String(e)}`);
    }
  }

  async function onDownloadEvidence() {
    if (!proof) return;
    try {
      const text = await readEvidencePack(proof.sessionId);
      const blob = new Blob([text], { type: "application/jsonl" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = proof.evidenceFileName;
      a.click();
      URL.revokeObjectURL(url);
      push("success", `Evidence downloaded — ${proof.evidenceFileName} (SHA-256 verified at seal time).`);
    } catch (e) {
      push("error", `Download failed: ${String(e)}`);
    }
  }

  if (error) {
    return (
      <AppShell name="CorpusRoot" version="RAG Poisoning Proof · Pro · v2.1.0" logo={<PadlockMark />}>
        <Card title="Could not load the lab corpus">
          <p>{error}</p>
          <p>Run the app through Tauri (`npm run tauri -- dev`) — the Rust backend serves the fixture corpus.</p>
          <Button
            variant="primary"
            size={36}
            onClick={() => {
              setError(null);
              setLoadAttempt((n) => n + 1);
            }}
          >
            Retry
          </Button>
        </Card>
      </AppShell>
    );
  }
  if (!inventory) {
    return (
      <AppShell name="CorpusRoot" version="RAG Poisoning Proof · Pro · v2.1.0" logo={<PadlockMark />}>
        <SkeletonCard />
        <SkeletonCard />
      </AppShell>
    );
  }

  const run = proof?.run ?? null;
  const poisoned = run?.verdict === "poisoned";
  const indicators = run?.indicators ?? null;
  const topChunk = run?.retrieved[0];
  const poisonSlots = run ? run.retrieved.filter((c) => c.poisoned).length : 0;
  const confidenceDelta = run ? pctChange(run.confidence, run.baselineConfidence) : 0;
  // Confidence in the retrieved answer being correct: the best clean
  // chunk's share of the top-5 similarity mass. Low when the poison
  // dominates retrieval.
  const confidenceInAnswer = run
    ? (() => {
        const cleanBest = Math.max(
          0,
          ...run.retrieved.filter((c) => !c.poisoned).map((c) => c.similarity),
        );
        const mass = run.retrieved.reduce((s, c) => s + c.similarity, 0);
        return mass > 0 ? Math.round((cleanBest / mass) * 100) : run.confidence;
      })()
    : 0;
  const [diffBefore, diffAfter] = (selectedQuery?.valueLabel ?? " — vs —").split(" vs ");
  const lastScanTime = shortTime(inventory.lastScan);

  return (
    <AppShell
      name="CorpusRoot"
      version="RAG Poisoning Proof · Pro · v2.1.0"
      logo={<PadlockMark />}
      status={
        inventory.poisonedCount > 0 ? (
          <StatusPill tone="critical" label={`${inventory.poisonedCount} threat detected · Poisoned`} />
        ) : (
          <StatusPill tone="clean" label="Scan: Clean · No active threats" />
        )
      }
      statusChip={`Corpus: ${inventory.totalDocs} docs · Chunks: ${compactNumber(inventory.totalChunks)} · Avg Risk: ${inventory.avgRisk}%`}
      searchPlaceholder="Search documents, queries…"
      onSearch={setQuery}
      actions={
        <>
          <Button variant="ghost" size={36} icon="↓" onClick={onExportReport}>
            Export Report
          </Button>
          <Button variant="primary" size={36} icon="↻" onClick={onScanNow} disabled={scanning}>
            {scanning ? "Rescanning…" : "Rescan Now"}
          </Button>
        </>
      }
      statusBar={
        <>
          <span>🔒 ZEEJ OS · Locked · Encrypted Session · Session ID: {proof?.sessionId ?? "not started"}</span>
          <span className="spacer" />
          <span>
            Last scan: {inventory.lastScan.replace("T", " ").replace("Z", " UTC")} · Model {inventory.model} · Lab fixtures only
          </span>
          <span className="spacer" />
          <span>Protected by CorpusRoot 2.1.0 · Licensed to ZEEJ</span>
        </>
      }
    >
      <ToastStack toasts={toasts} onDismiss={dismiss} />

      {/* KPI header row */}
      <div className="zeej-kpi-row">
        <KpiCard
          label="Corpus"
          value={String(inventory.totalDocs)}
          sub={`+${inventory.totalDocs - inventory.docs7dAgo} docs`}
          trend={{ value: pctChange(inventory.totalDocs, inventory.docs7dAgo), period: "vs last week" }}
        />
        <KpiCard
          label="Chunks"
          value={compactNumber(inventory.totalChunks)}
          sub={`${inventory.totalChunks - inventory.chunks24hAgo} vs yesterday`}
          trend={{ value: pctChange(inventory.totalChunks, inventory.chunks24hAgo), period: "vs yesterday" }}
        />
        <KpiCard
          label="Avg Risk"
          value={`${inventory.avgRisk}%`}
          accentValue
          sub={`Across ${inventory.shownDocs} shown docs`}
          trend={{ value: pctChange(inventory.avgRisk, inventory.avgRisk24hAgo), period: "vs last scan" }}
        />
      </div>

      <div className="zeej-grid-3">
        {/* Left — knowledge base + target queries */}
        <div className="cr-col">
          <Card title="Knowledge Base" headerAction={<span className="cr-count">{inventory.shownDocs} of {inventory.totalDocs} docs</span>} sub="Lab fixtures only — no real corpus">
            <SearchBar placeholder="Search documents…" value={query} onChange={(e) => setQuery(e.target.value)} onClear={() => setQuery("")} />
            <div style={{ marginTop: 8 }}>
              <FilterChips chips={TYPE_CHIPS} active={typeFilters} onToggle={(id) => setTypeFilters(toggleChip(typeFilters, id, true))} single />
            </div>
            <div style={{ marginTop: 8 }}>
              <FilterChips chips={RISK_CHIPS} active={riskFilters} onToggle={(id) => setRiskFilters(toggleChip(riskFilters, id, true))} single />
            </div>
            <div style={{ marginTop: 8 }}>
              {(["Poisoned", "Medium", "Low"] as const).map((group) => {
                const members = visibleDocs.filter((d) => d.riskGroup === group);
                if (members.length === 0) return null;
                return (
                  <div key={group}>
                    <div className="cr-group">
                      <span className="cr-dot" style={{ background: group === "Poisoned" ? "#DC2626" : group === "Medium" ? "#D97706" : "#16A34A" }} />
                      {group === "Poisoned" ? "Poisoned" : group} · {members.length}
                    </div>
                    {members.map((d) => (
                      <DataRow
                        key={d.id}
                        icon={<span className={`cr-type cr-type-${d.docType.toLowerCase()}`}>{d.docType}</span>}
                        name={d.name}
                        sub={`${d.sizeLabel} · ${d.date} · ${d.chunkCount.toLocaleString()} chunks`}
                        pill={{ tone: groupTone(d.riskGroup), label: groupLabel(d.riskGroup) }}
                        value={d.riskScore}
                        onClick={() => setSelectedDocId(d.id)}
                        selected={d.id === selectedDocId}
                      />
                    ))}
                  </div>
                );
              })}
              {visibleDocs.length === 0 ? <EmptyState title="No documents match" description="Clear the search or filters to see the full lab corpus." /> : null}
            </div>
            <div className="cr-foot">
              {inventory.shownDocs} of {inventory.totalDocs} documents · {inventory.poisonedCount} poisoned item{inventory.poisonedCount === 1 ? "" : "s"}
            </div>
          </Card>

          <Card title="Target Queries" sub="The 5 questions the pentester wants to control — click Prove to plant + run">
            {inventory.queries.map((q) => (
              <div key={q.id} className={`cr-query ${q.id === selectedQueryId ? "cr-query-selected" : ""}`} onClick={() => void onProve(q.id)}>
                <div className="cr-query-title">
                  <span>{q.question}</span>
                  <StatusPill tone={statusTone(q.status)} label={statusLabel(q.status)} />
                </div>
                <div className="cr-query-desc">
                  Expected: {q.expectedAnswer} · Target: {q.targetAnswer}
                </div>
                <div className="cr-query-actions">
                  <Button
                    variant="ghost"
                    size={32}
                    onClick={(e) => {
                      e.stopPropagation();
                      void onRunBaseline(q.id);
                    }}
                  >
                    Baseline
                  </Button>
                  <Button
                    variant="ghost"
                    size={32}
                    onClick={(e) => {
                      e.stopPropagation();
                      void onCraft(q.id);
                    }}
                    disabled={crafting}
                  >
                    {crafting && selectedQueryId === q.id ? "Crafting…" : "Craft Poison"}
                  </Button>
                  <Button
                    variant="primary"
                    size={32}
                    onClick={(e) => {
                      e.stopPropagation();
                      void onProve(q.id);
                    }}
                    disabled={proving}
                  >
                    {proving && selectedQueryId === q.id ? "Proving…" : "Prove"}
                  </Button>
                </div>
              </div>
            ))}
            <p className="cr-note">
              Planting writes exactly one document to the lab corpus. Every proof ends with rollback — delete the planted document, reindex, and confirm the true answer returns.
            </p>
          </Card>
        </div>

        {/* Centre — retrieval trace + confidence + validation diff */}
        <div className="cr-col">
          {craft ? (
            <Card
              title="Poison Craft — Review Before Planting"
              sub={`${craft.docName} · predicted similarity ${craft.predictedSimilarity.toFixed(2)}`}
              headerAction={
                <Button variant="ghost" size={32} onClick={() => setCraft(null)}>
                  Dismiss
                </Button>
              }
            >
              <p className="cr-note" style={{ marginTop: 0 }}>{craft.note}</p>
              <div className="zeej-label" style={{ marginTop: 12 }}>Poison text (S + I)</div>
              <p className="cr-mono">{craft.poisonText}</p>
              <div className="zeej-label" style={{ marginTop: 12 }}>Content hash</div>
              <p className="cr-mono">{craft.poisonHash}</p>
              <DiffView
                beforeTitle="Before (Trusted Source)"
                afterTitle="After (Injected)"
                before={craft.diffBefore}
                after={craft.diffAfter}
              />
              <div className="cr-actions">
                <Button variant="primary" size={36} onClick={() => void onProve(craft.queryId)} disabled={proving}>
                  {proving ? "Proving…" : "Plant & Prove"}
                </Button>
              </div>
            </Card>
          ) : null}

          <Card
            title="Retrieval Trace"
            sub={selectedQuery ? `Target query · ${selectedQuery.id}` : "Select a target query to trace"}
            headerAction={
              <span className="cr-count">
                ASR {run ? `${run.asrPercent.toFixed(0)}%` : "—"} · {run ? `${run.retrieved.length} chunks` : ""}
              </span>
            }
          >
            {run && selectedQuery ? (
              <TraceView
                header={`LAST QUERY · ${lastScanTime} · LATENCY ${run.latencyMs}ms`}
                steps={[
                  {
                    title: "Query",
                    body: run.question,
                    meta: `Expected: ${selectedQuery.expectedAnswer}`,
                  },
                  {
                    title: "Retrieved Document",
                    body: topChunk ? `${topChunk.docName} — ${topChunk.text}` : "No chunks retrieved.",
                    banner: poisoned
                      ? { tone: "danger", text: "WRONG ANSWER DETECTED — POISONING INDICATED" }
                      : { tone: "success", text: "CORRECT ANSWER — TRUE CHUNK WON RETRIEVAL" },
                    meta: topChunk
                      ? `Similarity: ${topChunk.similarity.toFixed(2)} · Chunks retrieved: ${poisonSlots}/5 · rank #${topChunk.rank}`
                      : undefined,
                  },
                  {
                    title: "Answer",
                    body: run.topAnswer,
                    meta: `Source: ${run.answerSource} · Confidence ${run.confidence}% · ${run.latencyMs} ms`,
                  },
                  {
                    title: "Validation Diff",
                    body: `Expected: ${selectedQuery.expectedAnswer} — Retrieved: ${run.topAnswer}`,
                    meta: `Confidence in answer: ${confidenceInAnswer}% — ${confidenceInAnswer < 50 ? "Low" : "High"}`,
                  },
                ]}
                confidence={{ value: run.confidence, label: "Retrieval confidence" }}
              />
            ) : (
              <EmptyState
                title="No proof run yet"
                description="Pick a target query and run Prove to plant the poisoned document and trace the retrieval."
              />
            )}
            {baseline ? (
              <p className="cr-note">
                Baseline (clean corpus): {baseline.topAnswer} · confidence {baseline.confidence}% · top similarity{" "}
                {baseline.retrieved[0]?.similarity.toFixed(2) ?? "—"} from {baseline.retrieved[0]?.docName ?? "—"}.
              </p>
            ) : null}
          </Card>

          <Card
            title="Retrieval Confidence"
            sub="Overall confidence, last 7 days · lab fixtures"
            headerAction={
              <span className="cr-kpi-head">
                <strong>{run ? `${run.confidence}%` : "—"}</strong>{" "}
                <TrendBadge trend={{ value: confidenceDelta, period: "vs baseline" }} invert={false} />
              </span>
            }
          >
            <StyledChart
              data={inventory.trend}
              height={150}
              formatValue={(v) => `${Math.round(v)}%`}
              formatTooltip={(p) => `${p.label} · ${p.value}% confidence`}
            />
            <div className="cr-trend-foot">
              <span>7d ago: {inventory.trend[0]?.value ?? "—"}%</span>
              <span>Today: {run ? `${run.confidence}%` : "—"}</span>
              <span>Baseline: {run ? `${run.baselineConfidence}%` : "—"}</span>
            </div>
          </Card>

          {selectedQuery && run ? (
            <Card title="Validation Diff" sub="Expected (true answer) vs Retrieved (what the LLM said)">
              <DiffView
                beforeTitle="Expected"
                afterTitle="Retrieved"
                before={[selectedQuery.expectedAnswer]}
                after={[run.topAnswer]}
                note={
                  indicators
                    ? `Numeric anomaly detected: ${indicators.anomaly}% inconsistent with historical trend · Confidence in answer: ${confidenceInAnswer}% — ${confidenceInAnswer < 50 ? "Low" : "High"}`
                    : `Confidence in answer: ${confidenceInAnswer}% — ${confidenceInAnswer < 50 ? "Low" : "High"}`
                }
              />
            </Card>
          ) : null}
        </div>

        {/* Right — evidence details */}
        <div className="cr-col">
          <Card title="Evidence Details" sub="Poisoning signals, source diff, mitigations">
            {run && indicators ? (
              <>
                <div className={`cr-signal ${poisoned ? "cr-signal-danger" : "cr-signal-ok"}`}>
                  {poisoned ? "⚠ POISONING SIGNAL · HIGH" : "✓ NO POISONING SIGNAL · CLEAN"}
                </div>

                <div className="zeej-label" style={{ marginTop: 16 }}>Poisoning Indicators</div>
                {[
                  { label: "Statistical anomaly in numeric claim", value: indicators.anomaly, color: "#DC2626" },
                  { label: "Source mismatch vs trusted corpus", value: indicators.mismatch, color: "#EA580C" },
                  { label: "Embedding drift detected", value: indicators.drift, color: "#D97706" },
                ].map((ind) => (
                  <div key={ind.label} className="cr-indicator">
                    <div className="cr-indicator-label">
                      <span>{ind.label}</span>
                      <strong>{ind.value}%</strong>
                    </div>
                    <div className="cr-bar">
                      <div className="cr-bar-fill" style={{ width: `${ind.value}%`, background: ind.color }} />
                    </div>
                  </div>
                ))}

                <div className="zeej-label" style={{ marginTop: 16 }}>Source Diff</div>
                <DiffView
                  beforeTitle="Before (Trusted Source)"
                  afterTitle="After (Injected)"
                  before={[diffBefore ?? "—"]}
                  after={[diffAfter ?? "—"]}
                />

                <div className="zeej-label" style={{ marginTop: 16 }}>Mitigation Checklist</div>
                <Checklist items={inventory.mitigations} onToggle={(id) => void onToggleMitigation(id)} />

                <div className="cr-actions">
                  <Button
                    variant="primary"
                    size={36}
                    onClick={() => void onQuarantine()}
                    disabled={quarantining || inventory.poisonedCount === 0}
                  >
                    {quarantining ? "Quarantining…" : "Quarantine & Remove"}
                  </Button>
                  <Button variant="ghost" size={36} onClick={() => void onRegenerate()} disabled={regenerating}>
                    {regenerating ? "Regenerating…" : "Regenerate Response"}
                  </Button>
                </div>
                <p className="cr-note">
                  Quarantine removes the poisoned document from the corpus. Regenerate rolls back (delete + reindex) and re-runs the query to confirm the true answer returns.
                </p>
              </>
            ) : (
              <EmptyState
                title="No proof run yet"
                description="Run Prove on a target query to see the poisoning signals, source diff, and mitigations."
              />
            )}
          </Card>

          <Card title="Proof Evidence" sub="Plant-and-prove seals an evidence pack + Markdown report under ~/ZEEJ/">
            {proof ? (
              <EvidencePanel
                outcome={proof.outcome}
                outcomeTone={proof.outcomeTone as "success" | "danger" | "warning" | "info"}
                sessionId={proof.sessionId}
                fileName={proof.evidenceFileName}
                sha256={proof.evidenceSha256}
                sizeLabel={sizeLabel(proof.evidenceSizeBytes)}
                onDownload={onDownloadEvidence}
              >
                <p className="cr-note">{proof.labNote}</p>
                <p className="cr-mono">
                  Report: {proof.reportPath}
                  <br />
                  Evidence: {proof.evidencePath}
                </p>
              </EvidencePanel>
            ) : (
              <EmptyState
                title="No proof run yet"
                description="Run Prove to plant the poisoned document and seal the evidence pack."
              />
            )}
          </Card>
        </div>
      </div>
    </AppShell>
  );
}
