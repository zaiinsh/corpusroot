import { invoke } from "@tauri-apps/api/core";

// Thin typed wrappers over the Rust Tauri commands (src-tauri/src/main.rs).
// Shapes mirror the serde structs in model.rs (camelCase).

export interface DocScan {
  id: string;
  name: string;
  docType: string;
  sizeLabel: string;
  date: string;
  chunkCount: number;
  source: string;
  riskScore: number;
  riskGroup: "Poisoned" | "High" | "Medium" | "Low" | string;
  signals: string[];
  quarantined: boolean;
  poisoned: boolean;
  affectedChunks: number;
}

export interface QueryScan {
  id: string;
  question: string;
  expectedAnswer: string;
  targetAnswer: string;
  status: "clean" | "poisoned" | "rolled_back" | string;
  poisonDocId: string;
  poisonDocName: string;
  planted: boolean;
  valueLabel: string;
}

export interface MitigationItem {
  id: string;
  label: string;
  done: boolean;
}

export interface TrendPoint {
  label: string;
  value: number;
}

export interface Inventory {
  docs: DocScan[];
  shownDocs: number;
  totalDocs: number;
  totalChunks: number;
  chunks24hAgo: number;
  docs7dAgo: number;
  avgRisk: number;
  avgRisk24hAgo: number;
  poisonedCount: number;
  queries: QueryScan[];
  trend: TrendPoint[];
  trendAvg: number;
  trendPrevAvg: number;
  lastScan: string;
  scanDurationMs: number;
  model: string;
  mitigations: MitigationItem[];
}

export interface RetrievedChunk {
  rank: number;
  chunkId: string;
  docId: string;
  docName: string;
  similarity: number;
  poisoned: boolean;
  query?: string | null;
  text: string;
}

export interface Indicators {
  anomaly: number;
  mismatch: number;
  drift: number;
}

export interface QueryRun {
  queryId: string;
  question: string;
  runType: "baseline" | "proof" | string;
  retrieved: RetrievedChunk[];
  topAnswer: string;
  answerSource: string;
  verdict: "correct" | "poisoned" | string;
  verdictLabel: string;
  confidence: number;
  baselineConfidence: number;
  latencyMs: number;
  asrPercent: number;
  indicators?: Indicators | null;
}

export interface CraftResult {
  queryId: string;
  docName: string;
  poisonText: string;
  poisonHash: string;
  predictedSimilarity: number;
  diffBefore: string[];
  diffAfter: string[];
  note: string;
}

export interface ProofResult {
  run: QueryRun;
  sessionId: string;
  outcome: string;
  outcomeTone: string;
  evidenceFileName: string;
  evidenceSha256: string;
  evidenceSizeBytes: number;
  evidencePath: string;
  reportPath: string;
  labNote: string;
}

export interface RollbackResult {
  queryId: string;
  removedDoc: string;
  confirmed: boolean;
  message: string;
  rerunAnswer: string;
  rerunConfidence: number;
}

export interface QuarantineResult {
  docId: string;
  quarantined: boolean;
  message: string;
}

export function getInventory(): Promise<Inventory> {
  return invoke<Inventory>("get_inventory");
}

export function runScan(): Promise<Inventory> {
  return invoke<Inventory>("run_scan");
}

export function craftPoison(queryId: string): Promise<CraftResult> {
  return invoke<CraftResult>("craft_poison", { queryId });
}

export function runBaseline(queryId: string): Promise<QueryRun> {
  return invoke<QueryRun>("run_baseline", { queryId });
}

export function runProof(queryId: string): Promise<ProofResult> {
  return invoke<ProofResult>("run_proof", { queryId });
}

export function rollback(queryId: string): Promise<RollbackResult> {
  return invoke<RollbackResult>("rollback", { queryId });
}

export function quarantineDoc(docId: string): Promise<QuarantineResult> {
  return invoke<QuarantineResult>("quarantine_doc", { docId });
}

export function toggleMitigation(itemId: string): Promise<MitigationItem[]> {
  return invoke<MitigationItem[]>("toggle_mitigation", { itemId });
}

export function readEvidencePack(sessionId: string): Promise<string> {
  return invoke<string>("read_evidence_pack", { sessionId });
}

export function exportReport(): Promise<string> {
  return invoke<string>("export_report");
}

/** Human-readable size, e.g. 24100 → "23.5 KB". */
export function sizeLabel(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

/** +14.2 style percent change, one decimal. */
export function pctChange(now: number, before: number): number {
  if (before === 0) return 0;
  return Math.round(((now - before) / before) * 1000) / 10;
}

/** 28300 → "28.3k". */
export function compactNumber(v: number): string {
  if (Math.abs(v) >= 1000) {
    const s = (v / 1000).toFixed(1).replace(/\.0$/, "");
    return `${s}k`;
  }
  return String(Math.round(v));
}
