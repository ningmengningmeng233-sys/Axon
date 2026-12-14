import {
  INTEGRITY_KEY,
  decodeFromImageData,
  unpackPayload,
  type WatermarkPage,
  type WatermarkPayload,
} from '../../src/shared/watermark/codec.ts';

export interface VerifyImageInput {
  width: number;
  height: number;
  data: Uint8ClampedArray;
}

export interface VerifyResult {
  detected: boolean;
  macOk: boolean;
  statusText: '校验通过' | '校验未通过' | '未检测到';
  payload: WatermarkPayload | null;
  captureTimeLocal: string | null;
  deviceShortId: string | null;
  pageLabel: string | null;
}

const PAGE_LABELS: Record<WatermarkPage, string> = {
  home: '主页 (home)',
  trends: '趋势 (trends)',
  dash: '概览 (dash)',
  verify: '模型验真 (verify)',
};

function formatLocalMinute(minuteEpoch: number): string {
  const dt = new Date(minuteEpoch * 60_000);
  if (Number.isNaN(dt.getTime())) {
    return String(minuteEpoch);
  }
  const pad = (n: number): string => String(n).padStart(2, '0');
  const y = dt.getFullYear();
  const m = pad(dt.getMonth() + 1);
  const d = pad(dt.getDate());
  const hh = pad(dt.getHours());
  const mm = pad(dt.getMinutes());
  return `${y}-${m}-${d} ${hh}:${mm}`;
}

function formatDeviceShortId(deviceId: number): string {
  const hex = (deviceId & 0xffffff).toString(16).toUpperCase().padStart(6, '0');
  return `#${hex}`;
}

export async function verifyImageData(
  imgData: VerifyImageInput,
  key: Uint8Array = INTEGRITY_KEY,
): Promise<VerifyResult> {
  const rawBytes = decodeFromImageData(imgData);
  if (rawBytes === null) {
    return {
      detected: false,
      macOk: false,
      statusText: '未检测到',
      payload: null,
      captureTimeLocal: null,
      deviceShortId: null,
      pageLabel: null,
    };
  }

  const unpacked = await unpackPayload(rawBytes, key);
  if (unpacked === null) {
    return {
      detected: false,
      macOk: false,
      statusText: '未检测到',
      payload: null,
      captureTimeLocal: null,
      deviceShortId: null,
      pageLabel: null,
    };
  }

  const { payload, macOk } = unpacked;
  return {
    detected: true,
    macOk,
    statusText: macOk ? '校验通过' : '校验未通过',
    payload,
    captureTimeLocal: formatLocalMinute(payload.minuteEpoch),
    deviceShortId: formatDeviceShortId(payload.deviceId),
    pageLabel: PAGE_LABELS[payload.page],
  };
}

function getHtmlEl(id: string): HTMLElement | null {
  const node = document.getElementById(id);
  return node instanceof HTMLElement ? node : null;
}

function getInputEl(id: string): HTMLInputElement | null {
  const node = document.getElementById(id);
  return node instanceof HTMLInputElement ? node : null;
}

function getImgEl(id: string): HTMLImageElement | null {
  const node = document.getElementById(id);
  return node instanceof HTMLImageElement ? node : null;
}

async function blobToImageData(blob: Blob): Promise<{
  imageData: VerifyImageInput;
  previewUrl: string;
}> {
  const previewUrl = URL.createObjectURL(blob);
  try {
    if (typeof createImageBitmap === 'function') {
      const bmp = await createImageBitmap(blob);
      const canvas = document.createElement('canvas');
      canvas.width = bmp.width;
      canvas.height = bmp.height;
      const ctx = canvas.getContext('2d', { willReadFrequently: true });
      if (!ctx) {
        bmp.close();
        throw new Error('无法创建画布上下文');
      }
      ctx.drawImage(bmp, 0, 0);
      bmp.close();
      const raw = ctx.getImageData(0, 0, canvas.width, canvas.height);
      return {
        imageData: { width: raw.width, height: raw.height, data: raw.data },
        previewUrl,
      };
    }

    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      el.onload = () => resolve(el);
      el.onerror = () => reject(new Error('无法读取图片'));
      el.src = previewUrl;
    });
    const canvas = document.createElement('canvas');
    canvas.width = img.naturalWidth || img.width;
    canvas.height = img.naturalHeight || img.height;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) {
      throw new Error('无法创建画布上下文');
    }
    ctx.drawImage(img, 0, 0);
    const raw = ctx.getImageData(0, 0, canvas.width, canvas.height);
    return {
      imageData: { width: raw.width, height: raw.height, data: raw.data },
      previewUrl,
    };
  } catch (err) {
    URL.revokeObjectURL(previewUrl);
    throw err;
  }
}

function formatDecodedNumber(n: number): string {
  if (!Number.isFinite(n)) return '—';
  return Number.isInteger(n) ? n.toLocaleString('zh-CN') : String(n);
}

function initDomVerifier(): void {
  const dropZone = getHtmlEl('drop-zone');
  const fileInput = getInputEl('file-input');
  const badge = getHtmlEl('result-badge');
  const metaEl = getHtmlEl('img-meta');
  const valEls = [getHtmlEl('val-0'), getHtmlEl('val-1'), getHtmlEl('val-2')];
  const timeEl = getHtmlEl('val-time');
  const deviceEl = getHtmlEl('val-device');
  const pageEl = getHtmlEl('val-page');
  const previewBox = getHtmlEl('preview-box');
  const previewImg = getImgEl('preview-img');

  let activePreviewUrl: string | null = null;

  const setFieldTexts = (res: VerifyResult): void => {
    if (badge) {
      badge.textContent = res.statusText;
      badge.setAttribute('data-state', !res.detected ? 'idle' : res.macOk ? 'ok' : 'fail');
    }
    if (res.payload === null) {
      for (const el of valEls) {
        if (el) el.textContent = '—';
      }
      if (timeEl) timeEl.textContent = '—';
      if (deviceEl) deviceEl.textContent = '—';
      if (pageEl) pageEl.textContent = '—';
      return;
    }
    for (let i = 0; i < 3; i++) {
      const el = valEls[i];
      if (el) el.textContent = formatDecodedNumber(res.payload.values[i]);
    }
    if (timeEl) timeEl.textContent = res.captureTimeLocal ?? '—';
    if (deviceEl) deviceEl.textContent = res.deviceShortId ?? '—';
    if (pageEl) pageEl.textContent = res.pageLabel ?? res.payload.page;
  };

  const processBlob = async (blob: Blob, label: string): Promise<void> => {
    if (badge) {
      badge.textContent = '正在解析...';
      badge.setAttribute('data-state', 'idle');
    }
    const t0 = performance.now();
    try {
      const { imageData, previewUrl } = await blobToImageData(blob);
      if (activePreviewUrl) {
        URL.revokeObjectURL(activePreviewUrl);
      }
      activePreviewUrl = previewUrl;
      if (previewImg && previewBox) {
        previewImg.src = previewUrl;
        previewBox.classList.add('is-visible');
      }

      const result = await verifyImageData(imageData);
      const elapsed = Math.round(performance.now() - t0);
      setFieldTexts(result);
      if (metaEl) {
        metaEl.textContent = `${label} · ${imageData.width}×${imageData.height} px · 耗时 ${elapsed} ms`;
      }
    } catch (err) {
      if (badge) {
        badge.textContent = '读取图片失败';
        badge.setAttribute('data-state', 'fail');
      }
      if (metaEl) {
        metaEl.textContent = err instanceof Error ? err.message : '未知错误';
      }
    }
  };

  if (fileInput) {
    fileInput.addEventListener('change', () => {
      const file = fileInput.files?.[0];
      if (file) {
        void processBlob(file, file.name || '本地文件');
      }
    });
  }

  if (dropZone) {
    dropZone.addEventListener('dragover', (ev) => {
      ev.preventDefault();
      dropZone.classList.add('is-dragover');
    });
    dropZone.addEventListener('dragleave', () => {
      dropZone.classList.remove('is-dragover');
    });
    dropZone.addEventListener('drop', (ev) => {
      ev.preventDefault();
      dropZone.classList.remove('is-dragover');
      const file = ev.dataTransfer?.files?.[0];
      if (file) {
        void processBlob(file, file.name || '拖入图片');
      }
    });
  }

  document.addEventListener('paste', (ev) => {
    const items = ev.clipboardData?.items;
    if (!items) return;
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (item.type.startsWith('image/')) {
        const blob = item.getAsFile();
        if (blob) {
          ev.preventDefault();
          void processBlob(blob, '剪贴板截图');
          return;
        }
      }
    }
  });
}

if (typeof document !== 'undefined' && typeof window !== 'undefined') {
  initDomVerifier();
}
