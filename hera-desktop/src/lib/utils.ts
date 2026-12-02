import { isTauri } from '@tauri-apps/api/core';
import * as logger from '@tauri-apps/plugin-log';

import toastManager from './toast-manager';

export function formatDiagnosticErrorPayload(
  err: unknown,
  pre?: string,
  route?: string,
): string {
  let summary: string;
  let stack: string | undefined;

  if (err instanceof Error) {
    summary =
      err.name && err.name !== 'Error'
        ? `${err.name}: ${err.message}`
        : err.message;
    stack = err.stack;
  } else if (typeof err === 'string') {
    summary = err;
  } else {
    try {
      summary = JSON.stringify(err);
    } catch {
      summary = String(err);
    }
  }

  const headline = pre != null ? `${pre}: ${summary}` : summary;
  const activeRoute =
    route ??
    (typeof window !== 'undefined' && window.location
      ? window.location.pathname
      : 'unknown');
  const parts = [headline, `route=${activeRoute}`];
  if (stack) {
    parts.push(`stack=${stack}`);
  }
  return parts.join(' | ');
}

/**
 * Friendly logging for caught errors
 * https://kentcdodds.com/blog/get-a-catch-block-error-message-with-typescript
 */
export function logAndNotifyError(
  err: unknown,
  pre?: string,
  isWarning = false,
  silent = false,
): void {
  let message: string;
  if (err instanceof Error) message = err.message;
  else message = String(err);

  if (pre != null) {
    message = `${pre}: ${message}`;
  }

  const detailed = formatDiagnosticErrorPayload(err, pre);

  if (isTauri()) {
    if (isWarning) {
      logger.warn(detailed).catch(() => console.warn(detailed));
    } else {
      logger.error(detailed).catch(() => console.error(detailed));
    }
  } else {
    if (isWarning) {
      console.warn(detailed);
    } else {
      console.error(detailed);
    }
  }

  if (silent === false) {
    toastManager.add({ title: message, type: 'danger' });
  }
}
