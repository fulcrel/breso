export interface CellLike {
  getWidth(): number;
  getChars(): string;
}

export interface LineLike {
  length: number;
  getCell(x: number): CellLike | undefined;
}

export interface SearchMatch {
  line: number;
  col: number;
  cellLength: number;
}

/**
 * Extracts trimmed text plus a UTF-16 character index -> terminal cell column map
 * so CJK wide characters (width 2) and surrogate-pair emoji map to exact xterm columns.
 */
export function buildLineTextWithCellMap(line: LineLike | undefined): {
  text: string;
  charToCol: number[];
} {
  if (!line) return { text: "", charToCol: [] };
  let text = "";
  const charToCol: number[] = [];
  for (let x = 0; x < line.length; x++) {
    const cell = line.getCell(x);
    if (!cell) continue;
    const width = cell.getWidth();
    if (width === 0) continue;
    const ch = cell.getChars() || " ";
    for (let k = 0; k < ch.length; k++) {
      charToCol.push(x);
    }
    text += ch;
  }
  const trimmed = text.replace(/\s+$/, "");
  return { text: trimmed, charToCol: charToCol.slice(0, trimmed.length) };
}

/**
 * Scans buffer lines bottom-up up to `maxMatches` so the newest terminal output is always
 * captured first, then returns matches in chronological top-to-bottom order.
 */
export function findBufferMatches(
  lineCount: number,
  getLine: (y: number) => LineLike | undefined,
  query: string,
  maxMatches = 500
): SearchMatch[] {
  const trimmed = query.trim();
  if (!trimmed || lineCount <= 0) return [];
  const lowerQ = trimmed.toLowerCase();
  const foundBottomUp: SearchMatch[] = [];

  for (let y = lineCount - 1; y >= 0 && foundBottomUp.length < maxMatches; y--) {
    const line = getLine(y);
    if (!line) continue;
    const { text, charToCol } = buildLineTextWithCellMap(line);
    if (!text) continue;
    const lowerLine = text.toLowerCase();
    const rowMatches: SearchMatch[] = [];
    let pos = 0;
    while (pos <= lowerLine.length - lowerQ.length) {
      const hit = lowerLine.indexOf(lowerQ, pos);
      if (hit === -1) break;
      const startCol = charToCol[hit] ?? hit;
      const endCharIdx = hit + lowerQ.length - 1;
      const endCol = charToCol[endCharIdx] ?? startCol;
      const endCell = line.getCell(endCol);
      const endWidth = Math.max(1, endCell?.getWidth() ?? 1);
      const cellLength = Math.max(1, endCol - startCol + endWidth);
      rowMatches.push({ line: y, col: startCol, cellLength });
      pos = hit + Math.max(1, lowerQ.length);
    }
    for (
      let r = rowMatches.length - 1;
      r >= 0 && foundBottomUp.length < maxMatches;
      r--
    ) {
      foundBottomUp.push(rowMatches[r]);
    }
  }

  return foundBottomUp.reverse();
}
