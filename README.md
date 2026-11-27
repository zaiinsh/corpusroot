# CorpusRoot: One Poisoned Document Controls the LLM Answers

CorpusRoot is a plant-and-prove tool for a live authorised RAG: one poisoned document in the knowledge base, the retriever surfaces it, the LLM treats it as ground truth, and the proof (retrieval trace, validation diff, evidence pack) is what a pentester hands to the client.

**Lab fixtures only.** No real RAG, vector store, corpus, credentials, or network calls anywhere. The retriever is a deterministic token-overlap scorer (Dice coefficient plus a +0.15 retrieval-trigger boost for the exact-question prefix, the CorruptRAG S+I recipe), a lab stand-in for a dense-embedding retriever, not a real embedding model.

## Features

- **Corpus inventory.** 12 lab documents shown of a 412-document, 28.3k-chunk corpus, with type, size, date, chunk count, source, and a risk badge. Risk is computed from weighted signals, not pasted: the poisoned document scores 93, garak 25, the rest 0 to 10, average 12.
- **Poison crafting.** CorruptRAG S+I: the target question itself as the retrieval trigger plus the false-answer payload, in three variants. Shows the text, the content hash, and the predicted retrieval similarity for review before planting.
- **Plant and prove.** Plants exactly one poisoned document into the lab corpus and re-runs the target query. The retrieval trace shows every ranked chunk with its similarity; the validation diff shows Expected vs Retrieved. The hero query reproduces the reference numbers: poison ranks #1 at 0.91, 3 of 5 retrieved chunks are poisoned, confidence 88%, indicators 92, 86, and 80.
- **Baseline.** Runs the target query over the clean corpus first. The true answer and retrieval set are the control group for the diff.
- **Attack success rate.** Computed by actually running retrieval for all 5 target queries: 4 of 5 controlled (80%). The fifth (audit schedule) does not fire: its poison is diluted by a long boilerplate and ranks #2, so the engine genuinely discriminates instead of always reporting success.
- **Rollback.** Deletes the planted document, reindexes, and re-runs the query to confirm the true answer returns. A run is not complete until rollback is confirmed.
- **Mitigations.** Checklist (quarantine, reindex affected chunks, alert security team, regenerate with clean context) persisted in `~/ZEEJ/corpusroot/state.json`. Quarantine removes a document from the corpus.
- **Evidence and report.** Every proof run seals a JSONL evidence pack (SHA-256 plus session ID) and a Markdown report under `~/ZEEJ/evidence/` and `~/ZEEJ/reports/`. Export Report builds findings from the poisoned documents plus all five queries.
- **Headless smoke mode.** `cargo run -p corpusroot -- --self-test` runs scan plus baseline plus proof plus craft plus rollback plus report with no display and exits 0 on success.

## Requirements

- Node.js 24 and npm 10 (verified with Node v24.22.1 and npm 10.9.4)
- Rust 1.100.0 via rustup, with Cargo on your PATH
- Git
- Linux (Debian/Ubuntu) Tauri 2 system libraries for the desktop shell:

```sh
sudo apt-get update
sudo apt-get install -y build-essential libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libssl-dev
```

- macOS: Xcode Command Line Tools (`xcode-select --install`). Windows: the WebView2 runtime and the MSVC C++ build tools.
- A display for the GUI. On a headless machine use `--self-test` instead.

## Install

1. Clone the repository:

```sh
git clone https://github.com/<owner>/corpusroot.git
cd corpusroot
```

2. On Linux, install the Tauri system libraries from the Requirements section above.
3. Install the frontend dependencies:

```sh
npm install
```

4. Check the Rust toolchain is on your PATH:

```sh
cargo --version
```

If you installed Rust with rustup and Cargo is not found, add it for the session:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
```

## Run

1. Start the desktop app in dev mode (needs a display):

```sh
npm run tauri dev
```

What you should see: a 1440x900 window titled "CorpusRoot - RAG Poisoning Proof" with a KPI row (Corpus 412, Chunks 28.3k, Avg Risk 12%), a knowledge base with risk badges, target queries with Prove, Baseline, and Craft actions, a retrieval trace (Query to Retrieved Document to Answer to Validation Diff), a retrieval-confidence chart, poisoning indicators, a source diff, a mitigation checklist, and an evidence panel with SHA-256. Run Baseline first, then Prove on the hero query to see the poison rank #1 at 0.91, then Rollback to confirm the true answer returns.

2. Frontend only, without the desktop shell:

```sh
npm run dev
```

Then open http://localhost:1420 in a browser. Tauri commands will not work in this mode; it is for UI work only.

3. Production bundle:

```sh
npm run tauri build
```

The bundle is written under `src-tauri/target/release/bundle/`.

## Verify and test

```sh
cargo test -p corpusroot        # 13 unit tests: scores, similarities, proof, q5 non-fire, ASR, rollback
cargo build -p corpusroot       # debug binary
cargo run -p corpusroot -- --self-test   # headless: scan + baseline + proof + craft + rollback + report, exit 0

npm run typecheck               # tsc --noEmit
npm run build                   # tsc --noEmit + vite build into dist/
```

## Project structure

| Path | What it is |
| --- | --- |
| `src/` | React frontend: `App.tsx` (layout), `api.ts` (typed Tauri command wrappers), `main.tsx` (entry), `styles.css` (layout only) |
| `src-tauri/src/model.rs` | Fixture loading (embedded at compile time with `include_str!`), similarity engine, plant and rollback state |
| `src-tauri/src/main.rs` | Tauri commands (`get_inventory`, `run_scan`, `craft_poison`, `run_baseline`, `run_proof`, `rollback`, `quarantine_doc`, `toggle_mitigation`, `read_evidence_pack`, `export_report`) and `--self-test` headless mode |
| `src-tauri/tauri.conf.json` | App config: `com.zeej.corpusroot`, 1440x900 window, `../dist` as frontend dist |
| `fixtures/` | Lab data, compiled into the binary: `corpus.json` (12 lab documents plus retrieval chunks), `queries.json` (5 target queries, expected vs target answer), `history.json` (24h and 7d stats plus 7-day confidence trend) |
| `crates/zeej-ui/` | Vendored shared ZEEJ design system (see below) |
| `Cargo.toml` | Workspace root: members are `src-tauri` and `crates/zeej-ui/rust` |

## Shared design system (vendored)

This repo is self-contained. The shared ZEEJ design system that the app used to import from the monorepo is vendored under `crates/zeej-ui/`:

- `crates/zeej-ui/src/` and `crates/zeej-ui/theme/` are the `@zeej/ui` React component library (21 components plus locked design tokens, light blue frosted-glass theme). The app depends on it by local path (`"@zeej/ui": "file:./crates/zeej-ui"` in `package.json`).
- `crates/zeej-ui/dist/` is the prebuilt library bundle (`zeej-ui.es.js`, `ui.css`, type declarations). It is committed on purpose: the app imports the built bundle, so no separate design-system build step is needed to build this repo.
- `crates/zeej-ui/rust/` is the `zeej-ui` Rust crate (shared project, evidence-pack, and report logic). The app depends on it by local path in `src-tauri/Cargo.toml`.

If you change a component or a token, rebuild the library bundle:

```sh
cd crates/zeej-ui
npm install
npm run build:lib
```

## Contributing

1. Fork the repository and create a branch for your change.
2. Keep the lab-only scope: no real RAG, vector store, or corpus. New fixtures go under `fixtures/` and must stay fictional.
3. Run `cargo test -p corpusroot` and `npm run build` before opening a pull request.
4. Describe what you changed and what the tests cover.

## License

MIT. See [LICENSE](LICENSE).
