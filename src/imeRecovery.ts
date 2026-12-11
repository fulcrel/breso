/**
 * Deterministic recovery tracker for macOS WKWebView + xterm.js IME drops.
 *
 * On macOS WebKit/WKWebView, Chinese IME punctuation (e.g. `，`, `。`, `？`, `：`, `；`)
 * frequently commits via `input(insertText)` or rapid `compositionstart`/`compositionend`
 * while xterm.js's `_keyDownSeen` is true or after `CompositionHelper`'s `setTimeout(0)`
 * check has already run, silently dropping the first punctuation press.
 *
 * This tracker records genuine `term.onData` emissions from xterm.js and determines
 * whether a committed `insertText` / `compositionend` string was already emitted by
 * xterm.js or needs to be recovered — guaranteeing zero dropped punctuation and zero
 * duplicates even on rapid repeated punctuation (`，，`).
 */
export interface XtermEmitRecord {
  seq: number;
  data: string;
  consumed: boolean;
}

export class ImeRecoveryTracker {
  private emitSeq = 0;
  private strokeId = 0;
  private emits: XtermEmitRecord[] = [];
  private recoveredStrokes = new Set<number>();

  /** Call on capture-phase `keydown` on xterm's helper textarea. */
  beginKeystroke(): { strokeId: number; baselineSeq: number } {
    this.strokeId += 1;
    if (this.recoveredStrokes.size > 32) {
      this.recoveredStrokes.clear();
    }
    return { strokeId: this.strokeId, baselineSeq: this.emitSeq };
  }

  /** Call whenever `term.onData` fires from xterm.js itself. */
  recordXtermEmit(data: string): void {
    this.emitSeq += 1;
    this.emits.push({ seq: this.emitSeq, data, consumed: false });
    if (this.emits.length > 24) {
      this.emits.shift();
    }
  }

  /**
   * Check after xterm's microtasks/`setTimeout(0)` have settled whether `text`
   * still needs to be emitted. Returns `true` if xterm dropped `text` and caller
   * should dispatch it; returns `false` if xterm already emitted it or this stroke
   * was already recovered.
   */
  shouldRecover(strokeId: number, baselineSeq: number, text: string): boolean {
    if (!text) return false;
    if (this.recoveredStrokes.has(strokeId)) return false;

    const match = this.emits.find(
      (e) =>
        !e.consumed &&
        e.seq > baselineSeq &&
        (e.data === text || e.data.includes(text))
    );
    if (match) {
      match.consumed = true;
      return false;
    }

    this.recoveredStrokes.add(strokeId);
    return true;
  }
}
