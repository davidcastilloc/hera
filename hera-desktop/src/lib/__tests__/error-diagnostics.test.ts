import { describe, expect, it } from 'vitest';

import { formatDiagnosticErrorPayload } from '../utils';

describe('formatDiagnosticErrorPayload', () => {
  it('includes error name, message, prefix, route, and stack trace for Error instances', () => {
    const err = new Error(
      'error returned from database: (code: 5) database is locked',
    );
    const payload = formatDiagnosticErrorPayload(
      err,
      'LibraryAPI.scan',
      '/settings/library',
    );

    expect(payload).toContain('LibraryAPI.scan');
    expect(payload).toContain('database is locked');
    expect(payload).toContain('route=/settings/library');
    expect(payload).toContain('stack=');
  });

  it('handles raw string and unknown object rejections safely', () => {
    const strPayload = formatDiagnosticErrorPayload(
      'error returned from database: (code: 5) database is locked',
      'IPC',
      '/library',
    );
    expect(strPayload).toContain(
      'IPC: error returned from database: (code: 5) database is locked',
    );
    expect(strPayload).toContain('route=/library');

    const objPayload = formatDiagnosticErrorPayload(
      { code: 5, detail: 'locked' },
      undefined,
      '/',
    );
    expect(objPayload).toContain('"code":5');
  });
});
