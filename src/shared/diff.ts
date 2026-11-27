export interface DiffLine {
  kind: 'add' | 'del' | 'hunk' | 'ctx';
  text: string;
}

export function parseUnifiedDiffLines(diff: string): DiffLine[] {
  if (!diff) return [];
  return diff.split(/\r?\n/).map((line) => {
    if (line.startsWith('@@')) {
      return { kind: 'hunk', text: line };
    }
    if (line.startsWith('+') && !line.startsWith('+++')) {
      return { kind: 'add', text: line };
    }
    if (line.startsWith('-') && !line.startsWith('---')) {
      return { kind: 'del', text: line };
    }
    return { kind: 'ctx', text: line };
  });
}
