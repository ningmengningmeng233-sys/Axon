import {
  createOrbCanvasController,
  normalizeOrbSize,
  normalizeOrbSkin,
  ORB_SKINS,
  ORB_USAGE_TIERS,
  renderOrbSkinSnapshots,
  type OrbCanvasController,
  type OrbMeterTier,
  type OrbSizeTier,
  type OrbSkinId,
} from '../ball/orb_canvas.ts';
import { initGlisseGlass } from '../shared/glisse_glass.ts';
import { renderIcon } from '../shared/icons.ts';
import {
  DEFAULT_APPEARANCE_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type AppearanceConfig,
  type AppStateSnapshot,
  type WindowBehavior,
} from '../shared/ipc.ts';
import { byId, domEl as mk, evOn, setAttr } from '../shared/format.ts';
import {
  applyAppearanceToDocument,
  clearBackgroundCache,
  primeBackgroundCache,
  syncCustomBackground,
  THEME_PRESETS,
  type ThemePreset,
} from '../shared/themes.ts';
import { installPrismPointerFx } from '../shared/prism_fx.ts';
import { getWindowBehaviorMeta, isMiniCardViewport, nextWindowBehavior } from './logic.ts';
import {
  appStore,
  bridgeCtrl,
  buttonById,
  coreCtrl,
  CUSTOM_SKIN_KEY,
  fail,
  failMsg,
  homeCtrl,
  inputById,
  isWindowBehavior,
  mkBtn,
  onClick,
  registerAppearanceCtrl,
  routerCtrl,
  selectById,
  setChk,
  setHid,
  settingsCtrl,
  setTxt,
  toast,
  type PanelCtx,
} from './ctx.ts';

const ORB_SKIN_DEFS: ReadonlyArray<readonly [string, string, string]> = [
  ['prism', '黑曜光棱', '图标'],
  ['bridge', '彗星极光', '极光'],
  ['plasma', '特斯拉离子', '离子'],
  ['galaxy', '微缩星河', '星河'],
  ['glass', '琉璃液珠', '琉璃'],
  ['caustic', '水波焦散', '焦散'],
  ['light', '钛金虹彩', '钛金'],
];

const UPLOAD_ORB_SVG =
  '<svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.2" y="3" width="11.6" height="10" rx="2"></rect><circle cx="5.8" cy="6.4" r="1.1"></circle><path d="M13.5 10.5l-3.1-3-3.5 3.5-1.5-1.4-2.8 2.6"></path></svg>';

const PREVIEW_TIER_DESC: Record<OrbMeterTier, string> = {
  calm: '试色：平稳（<60%）· 翡翠青光，轻盈呼吸',
  active: '试色：活跃（60-90%）· 电光紫蓝，流畅跃动',
  warm: '试色：偏高（90-130%）· 琥珀金预警，光流加速',
  hot: '试色：爆表（>130%）· 绯红警示，高能沸腾',
};

function renderWindowBehaviorIcon(behavior: WindowBehavior): SVGSVGElement {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  setAttr(svg, 'viewBox', '0 0 24 24');
  setAttr(svg, 'width', '13');
  setAttr(svg, 'height', '13');
  svg.innerHTML =
    behavior === 'topmost'
      ? '<path d="M12 19V5M6 11l6-6 6 6M5 3h14"/>'
      : behavior === 'desktop'
        ? '<path d="M12 5v14M6 13l6 6 6-6M5 21h14"/>'
        : '<rect x="4" y="5" width="16" height="14" rx="2"/><path d="M4 9.5h16"/>';
  return svg;
}

function compressBgImage(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error('读取图片失败'));
    reader.onload = () => {
      if (typeof reader.result !== 'string') return reject(new Error('图片格式无效'));
      const src = reader.result;
      const img = new Image();
      img.onerror = () => reject(new Error('图片解码失败'));
      img.onload = () => {
        const maxEdge = 1280;
        const scale = Math.min(1, maxEdge / Math.max(1, img.width, img.height));
        const w = Math.max(1, Math.round(img.width * scale));
        const h = Math.max(1, Math.round(img.height * scale));
        const cv = document.createElement('canvas');
        cv.width = w;
        cv.height = h;
        const ctx2d = cv.getContext('2d');
        if (!ctx2d) return resolve(src);
        ctx2d.drawImage(img, 0, 0, w, h);
        const out = cv.toDataURL('image/webp', 0.82);
        resolve(out.startsWith('data:image/webp') ? out : cv.toDataURL('image/jpeg', 0.82));
      };
      img.src = src;
    };
    reader.readAsDataURL(file);
  });
}

export function initAppearanceCtrl(ctx: PanelCtx): void {
  const { shell, s } = ctx;
  const skinPickerPopover = byId('skin-picker-popover');
  const btnSkinPicker = buttonById('btn-skin-picker');
  const settingsDrawer = byId('settings-drawer');
  const optShowBall = inputById('opt-show-ball');
  const sliderGlassOpacity = inputById('slider-glass-opacity');
  const sliderGlassBlur = inputById('slider-glass-blur');
  const sliderUiZoom = inputById('slider-ui-zoom');
  const selWindowsBackdrop = selectById('sel-windows-backdrop');
  const inputAccentColor = inputById('input-accent-color');
  const inputBgImage = inputById('input-bg-image');
  const sliderBgOpacity = inputById('slider-bg-opacity');
  const customOrbImgInput = byId('input-custom-orb-img') as HTMLInputElement | null;
  const orbPreviewStage = byId('orb-preview-stage');
  let orbPreviewCanvas = byId('orb-preview-canvas') as HTMLCanvasElement | null;
  const orbPreviewImg = byId('orb-preview-img') as HTMLImageElement | null;
  const orbUsageDemoWrap = byId('orb-usage-demo');

  let appearanceSaveTimer: number | null = null;
  let orbThumbsHydrated = false;
  let previewOrb: OrbCanvasController | null = null;
  let activeOrbSkinId: OrbSkinId = 'prism';
  let hoveredOrbSkinId: OrbSkinId | null = null;
  let previewDemoTier: OrbMeterTier = 'calm';
  let currentBallSize: OrbSizeTier = 'md';
  let lastOrbPickerAt = 0;
  let skinBallToggleBtn: HTMLButtonElement | null = null;
  let skinBallStatePill: HTMLElement | null = null;

  const syncMiniCardMode = () => {
    const w = shell.clientWidth || window.innerWidth;
    const h = shell.clientHeight || window.innerHeight;
    const currentAppearance = s.app;
    const mini = isMiniCardViewport(w, h, currentAppearance.ui_zoom);
    shell.classList.toggle('is-mini-card', mini);
    shell.dataset.bp = w < 400 ? 'xs' : w < 570 ? 'sm' : w < 760 ? 'md' : w < 900 ? 'lg' : 'xl';
    shell.classList.toggle('is-narrow-panel', w < 760);
    shell.classList.toggle('is-wide-panel', w >= 760);
    shell.classList.toggle('is-xl-panel', w >= 900);
  };
  syncMiniCardMode();
  evOn(window, 'resize', syncMiniCardMode);
  if (typeof ResizeObserver !== 'undefined') {
    const shellRo = new ResizeObserver(() => {
      syncMiniCardMode();
      settingsCtrl.syncSetSplit();
    });
    shellRo.observe(shell);
    ctx.unlisteners.push(() => shellRo.disconnect());
  }

  const syncSkinBallToggle = (show: boolean): void => {
    if (skinBallToggleBtn) skinBallToggleBtn.classList.toggle('is-on', show);
    if (skinBallStatePill) skinBallStatePill.textContent = show ? '已开启' : '已隐藏';
  };

  const syncCustomSkinButton = () => setHid('btn-clear-custom-skin', !localStorage.getItem(CUSTOM_SKIN_KEY));

  const hydrateOrbSkinThumbnails = (): void => {
    if (orbThumbsHydrated) return;
    const snapshots = renderOrbSkinSnapshots(96);
    if (Object.keys(snapshots).length === 0) return;
    orbThumbsHydrated = true;
    document.querySelectorAll<HTMLElement>('[data-orb-thumb]').forEach((slot) => {
      const id = normalizeOrbSkin(slot.dataset.orbThumb);
      const url = snapshots[id];
      if (!url) return;
      const img = document.createElement('img');
      img.className = 'orb-thumb-img';
      img.src = url;
      img.alt = '';
      img.draggable = false;
      slot.replaceChildren(img);
    });
  };

  const disposePreviewOrb = (): void => {
    if (!previewOrb) return;
    previewOrb.dispose();
    previewOrb = null;
    if (orbPreviewCanvas?.parentElement) {
      const fresh = document.createElement('canvas');
      fresh.id = 'orb-preview-canvas';
      fresh.className = orbPreviewCanvas.className;
      fresh.width = 256;
      fresh.height = 256;
      fresh.hidden = orbPreviewCanvas.hidden;
      setAttr(fresh, 'aria-hidden', 'true');
      orbPreviewCanvas.replaceWith(fresh);
      orbPreviewCanvas = fresh;
    }
  };

  const syncOrbPreviewStage = (): void => {
    const targetSkin = hoveredOrbSkinId ?? activeOrbSkinId;
    const customUrl = localStorage.getItem(CUSTOM_SKIN_KEY);
    const showCustom = Boolean(customUrl) && hoveredOrbSkinId === null;
    const meta = ORB_SKINS.find(([id]) => id === targetSkin) ?? ORB_SKINS[0];
    const tierMeta = ORB_USAGE_TIERS.find((t) => t.id === previewDemoTier) ?? ORB_USAGE_TIERS[0];

    setTxt('orb-preview-name', showCustom ? '自定义图片' : meta[1]);
    setTxt('orb-preview-tag', showCustom ? '本地 256×256' : meta[2]);
    setTxt('orb-preview-desc', showCustom ? '已应用自定义图片（点右侧“恢复内置”可看变色效果）' : PREVIEW_TIER_DESC[previewDemoTier]);

    if (orbPreviewImg && orbPreviewCanvas) {
      if (showCustom && customUrl) {
        orbPreviewImg.src = customUrl;
        orbPreviewImg.hidden = false;
        orbPreviewCanvas.hidden = true;
      } else {
        orbPreviewImg.hidden = true;
        orbPreviewImg.removeAttribute('src');
        orbPreviewCanvas.hidden = false;
      }
    }

    const drawerVisible = Boolean(settingsDrawer && !settingsDrawer.hidden);
    if (drawerVisible) hydrateOrbSkinThumbnails();
    if (!drawerVisible || showCustom || !orbPreviewCanvas) {
      if (!drawerVisible) disposePreviewOrb();
      return;
    }
    if (!previewOrb) {
      previewOrb = createOrbCanvasController(orbPreviewCanvas);
    }
    previewOrb.update('working', targetSkin, false);
    previewOrb.setUsageRatio(tierMeta.demoRatio);
    previewOrb.setTelemetry(42, Math.round(tierMeta.demoRatio * 360_000), 0.72);
  };

  const syncOrbUsageDemoButtons = (): void => {
    orbUsageDemoWrap?.querySelectorAll<HTMLButtonElement>('.orb-tier-btn').forEach((btn) => {
      const on = btn.dataset.tier === previewDemoTier;
      btn.classList.toggle('active', on);
      setAttr(btn, 'aria-pressed', String(on));
    });
  };

  if (orbUsageDemoWrap) {
    for (const tier of ORB_USAGE_TIERS) {
      const on = tier.id === previewDemoTier;
      const btn = mkBtn(`orb-tier-btn${on ? ' active' : ''}`);
      btn.dataset.tier = tier.id;
      setAttr(btn, 'aria-pressed', String(on));
      btn.style.setProperty('--tier-dot', tier.dotColor);
      btn.title = `预览今日用量达到 ${tier.range} 时的悬浮球变色效果`;
      btn.append(mk('span', 'orb-tier-dot'), mk('span', '', tier.label), mk('span', 'orb-tier-range', tier.range));
      evOn(btn, 'click', () => {
        previewDemoTier = tier.id;
        syncOrbUsageDemoButtons();
        syncOrbPreviewStage();
      });
      orbUsageDemoWrap.append(btn);
    }
  }

  if (orbPreviewStage) evOn(orbPreviewStage, 'pointermove', (e) => {
    if (!previewOrb) return;
    const r = orbPreviewStage.getBoundingClientRect();
    previewOrb.setPointer(((e.clientX - r.left) / Math.max(1, r.width) - 0.5) * 2, ((e.clientY - r.top) / Math.max(1, r.height) - 0.5) * 2, true);
  });
  evOn(orbPreviewStage, 'pointerleave', () => previewOrb?.setPointer(0, 0, false));

  if (settingsDrawer && typeof MutationObserver !== 'undefined') {
    const obs = new MutationObserver(() => {
      if (settingsDrawer.hidden) disposePreviewOrb();
      else syncOrbPreviewStage();
    });
    obs.observe(settingsDrawer, { attributes: true, attributeFilter: ['hidden'] });
  }

  const syncBallSizeUi = (raw?: string | null): void => {
    currentBallSize = normalizeOrbSize(raw);
    document.querySelectorAll<HTMLButtonElement>('#seg-ball-size [data-ball-size]').forEach((btn) => {
      const on = btn.dataset.ballSize === currentBallSize;
      btn.classList.toggle('active', on);
      setAttr(btn, 'aria-pressed', String(on));
    });
  };
  document.querySelectorAll<HTMLButtonElement>('#seg-ball-size [data-ball-size]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const sz = normalizeOrbSize(btn.dataset.ballSize);
      const label = sz === 'sm' ? '小巧' : sz === 'lg' ? '醒目' : '标准';
      syncBallSizeUi(sz);
      const snap = appStore.get();
      if (snap) snap.config.ball_size = sz;
      bridgeCtrl.saveCfg({ ball_size: sz }, `悬浮球已切为「${label}」尺寸`);
    });
  });

  const syncActiveOrbSkinUi = (skinId: string): void => {
    const active = normalizeOrbSkin(skinId);
    activeOrbSkinId = active;
    const hasCustom = Boolean(localStorage.getItem(CUSTOM_SKIN_KEY));
    document.querySelectorAll<HTMLButtonElement>('.skin-card[data-skin], .orb-swatch-btn[data-skin]').forEach((btn) => {
      btn.classList.toggle('active', !hasCustom && btn.dataset.skin === active);
    });
    document.querySelectorAll<HTMLButtonElement>('[data-skin-upload]').forEach((btn) => {
      btn.classList.toggle('active', hasCustom);
    });
    syncOrbPreviewStage();
  };

  const selectBuiltinOrbSkin = (id: string, name: string): void => {
    localStorage.removeItem(CUSTOM_SKIN_KEY);
    syncCustomSkinButton();
    syncActiveOrbSkinUi(id);
    const snap = appStore.get();
    if (snap) snap.config.skin = id;
    void ipc.clearBallCustomSkin().catch(failMsg('清除自定义悬浮球皮肤失败'));
    bridgeCtrl.saveCfg({ skin: id }, `已切换悬浮球「${name}」`);
  };

  const triggerCustomOrbImagePicker = (): void => {
    if (!customOrbImgInput) return;
    const now = Date.now();
    if (now - lastOrbPickerAt < 1500) return;
    lastOrbPickerAt = now;
    customOrbImgInput.value = '';
    customOrbImgInput.click();
  };

  if (customOrbImgInput) evOn(customOrbImgInput, 'change', () => {
    const file = customOrbImgInput.files?.[0];
    if (!file) return;
    if (!/^image\/(png|jpeg|webp)$/i.test(file.type)) {
      toast('请选择 PNG / JPG / WebP 图片');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const rawUrl = typeof reader.result === 'string' ? reader.result : '';
      if (!rawUrl) return;
      const imgEl = new Image();
      imgEl.onload = () => {
        try {
          const size = 256;
          const cv = document.createElement('canvas');
          cv.width = size;
          cv.height = size;
          const ctx2d = cv.getContext('2d');
          if (!ctx2d) return;
          const side = Math.min(imgEl.naturalWidth || size, imgEl.naturalHeight || size);
          const sx = Math.max(0, Math.round(((imgEl.naturalWidth || size) - side) / 2));
          const sy = Math.max(0, Math.round(((imgEl.naturalHeight || size) - side) / 2));
          ctx2d.drawImage(imgEl, sx, sy, side, side, 0, 0, size, size);
          const dataUrl = cv.toDataURL('image/png');
          localStorage.setItem(CUSTOM_SKIN_KEY, dataUrl);
          syncCustomSkinButton();
          syncActiveOrbSkinUi(appStore.get()?.config.skin ?? 'prism');
          void ipc.setBallCustomSkin(dataUrl).then(() => toast('已更换自定义悬浮球图片')).catch(fail);
        } catch (e) {
          toast(`处理图片失败：${formatIpcError(e)}`);
        }
      };
      imgEl.src = rawUrl;
    };
    reader.readAsDataURL(file);
  });

  const syncAppearanceControls = (appearance: AppearanceConfig) => {
    s.app = appearance;
    const presetMeta = THEME_PRESETS.find((p) => p.id === appearance.theme_preset) ?? THEME_PRESETS[0];
    setTxt('summary-appearance', presetMeta.label);
    document.querySelectorAll<HTMLButtonElement>('.theme-preset-card, .skin-option').forEach((chip) => {
      chip.classList.toggle('active', chip.dataset.presetId === appearance.theme_preset);
    });
    const isOptical = presetMeta.surfaceStyle === 'optical';
    if (sliderGlassOpacity) {
      sliderGlassOpacity.value = String(appearance.glass_opacity);
      sliderGlassOpacity.disabled = isOptical;
      sliderGlassOpacity.title = isOptical ? '当前光学皮肤为固定材质光泽，无需手调透明度' : '';
    }
    setTxt('val-glass-opacity', `${appearance.glass_opacity}%`);
    if (sliderGlassBlur) {
      sliderGlassBlur.value = String(appearance.glass_blur);
      sliderGlassBlur.disabled = isOptical;
      sliderGlassBlur.title = isOptical ? '当前光学皮肤为固定锐利材质，无需调模糊度' : '';
    }
    setTxt('val-glass-blur', `${appearance.glass_blur}px`);
    if (sliderUiZoom) sliderUiZoom.value = String(appearance.ui_zoom);
    setTxt('val-ui-zoom', `${appearance.ui_zoom}%`);
    if (selWindowsBackdrop) selWindowsBackdrop.value = appearance.windows_backdrop;
    if (inputAccentColor) inputAccentColor.value = appearance.accent_color ?? presetMeta.colors.accent;
    setHid('btn-clear-bg-image', !appearance.background_image_rev);
    setHid('bg-opacity-row', !appearance.background_image_rev);
    if (sliderBgOpacity) sliderBgOpacity.value = String(appearance.background_opacity);
    setTxt('val-bg-opacity', `${appearance.background_opacity}%`);
  };

  const applyAndSyncAppearance = (partial: Partial<AppearanceConfig>, themeHint?: AppStateSnapshot['theme']) => {
    const resolved = applyAppearanceToDocument(partial, themeHint, document);
    if (isTauriRuntime()) {
      void syncCustomBackground(resolved.background_image_rev, ipc.getBackgroundImage, document);
    }
    syncAppearanceControls(resolved);
    syncMiniCardMode();
    homeCtrl.renderOver();
    homeCtrl.renderLim();
    homeCtrl.renderCli();
    homeCtrl.renderHeat();
    routerCtrl.renderSub();
    routerCtrl.renderToolboxes();
    return resolved;
  };

  const previewAndSaveAppearance = (patch: Partial<AppearanceConfig>, themeHint?: AppStateSnapshot['theme']) => {
    const next = applyAndSyncAppearance({ ...s.app, ...patch }, themeHint);
    if (appearanceSaveTimer !== null) window.clearTimeout(appearanceSaveTimer);
    appearanceSaveTimer = window.setTimeout(() => {
      if (!isTauriRuntime()) return;
      coreCtrl.runSnap(ipc.updateAppearance(next), undefined, '保存外观失败');
    }, 120);
  };

  const applyPreset = (preset: ThemePreset) => {
    previewAndSaveAppearance(
      {
        ...s.app,
        theme_preset: preset.id,
        glass_opacity: preset.defaultOpacity,
        glass_blur: preset.defaultBlur,
        accent_color: null,
      },
      preset.baseTheme,
    );
    settingsCtrl.closeMenus();
  };

  const presetChipsWrap = byId('theme-preset-chips');
  if (presetChipsWrap) {
    for (const preset of THEME_PRESETS) {
      const card = mkBtn('theme-preset-card');
      card.dataset.presetId = preset.id;

      const preview = mk('span', 'theme-card-preview');
      preview.style.background =
        preset.surfaceStyle === 'glass'
          ? `linear-gradient(135deg, ${preset.colors.bg}, ${preset.surface.popover})`
          : preset.surface.card;
      preview.style.borderColor = preset.surface.cardBorder;
      const horizonA = mk('span', 'theme-card-horizon');
      horizonA.style.background = preset.surface.horizonA;
      const horizonB = mk('span', 'theme-card-horizon');
      horizonB.style.background = preset.surface.horizonB;
      const dot = mk('span', 'theme-card-dot');
      dot.style.background = preset.colors.accent;
      dot.style.boxShadow = `0 0 8px ${preset.colors.accent}`;
      preview.append(horizonA, horizonB, dot);

      const head = mk('span', 'theme-card-head');
      head.append(
        mk('span', 'theme-card-name', preset.label),
        mk('span', 'theme-card-material', preset.surfaceStyle === 'optical' ? '光学' : '玻璃'),
      );

      card.append(preview, head, mk('span', 'theme-card-tagline', preset.tagline));
      evOn(card, 'click', () => applyPreset(preset));
      presetChipsWrap.append(card);
    }
  }

  let openingDreamSkin = false;
  const openDreamSkinPrism = (): void => {
    settingsCtrl.closeMenus();
    if (openingDreamSkin) return;
    if (!isTauriRuntime()) {
      toast('未检测到梦境换肤 Prism，请先安装或指定程序');
      routerCtrl.openHub('apps');
      return;
    }
    openingDreamSkin = true;
    void ipc.hubServiceAction('dreamskin-prism', 'start_local').then((r) => {
      if (r.ok) {
        void routerCtrl.refreshHub();
        void ipc.openExternalUrl(r.url || 'http://127.0.0.1:17420').catch(fail);
      } else {
        toast('未检测到梦境换肤 Prism，请先安装或指定程序');
        routerCtrl.openHub('apps');
      }
    }).catch(() => {
      toast('未检测到梦境换肤 Prism，请先安装或指定程序');
      routerCtrl.openHub('apps');
    }).finally(() => {
      openingDreamSkin = false;
    });
  };

  if (skinPickerPopover) {
    for (const preset of THEME_PRESETS) {
      const item = mkBtn('skin-option');
      item.dataset.presetId = preset.id;
      const swatch = mk('span', 'skin-option-swatch');
      swatch.style.setProperty('--skin-bg', preset.surface.floor);
      swatch.style.setProperty('--skin-accent', preset.colors.accent);
      const text = mk('span', 'skin-option-text');
      text.append(mk('span', 'skin-option-name', preset.label), mk('span', 'skin-option-tagline', preset.tagline));
      const checkEl = mk('span', 'skin-option-check');
      checkEl.append(renderIcon('check', { size: 12 }));
      item.append(swatch, text, checkEl);
      evOn(item, 'click', (ev) => {
        ev.stopPropagation();
        applyPreset(preset);
      });
      skinPickerPopover.append(item);
    }

    skinPickerPopover.append(mk('div', 'skin-menu-divider'));
    const orbHead = mk('div', 'skin-menu-subhead');
    const previewJumpBtn = mkBtn('skin-menu-preview-link', '放大预览与试色 ›');
    evOn(previewJumpBtn, 'click', (ev) => {
      ev.stopPropagation();
      settingsCtrl.closeMenus();
      settingsCtrl.openSetGroup('window');
      window.setTimeout(() => {
        syncOrbPreviewStage();
        byId('orb-preview-studio')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }, 90);
    });
    orbHead.append(mk('span', '', '悬浮球皮肤'), previewJumpBtn);
    skinPickerPopover.append(orbHead);

    const orbRow = mk('div', 'skin-orb-row');
    for (const [id, name, shortName] of ORB_SKIN_DEFS) {
      const btn = mkBtn('orb-swatch-btn');
      btn.dataset.skin = id;
      btn.title = id === 'prism' ? `${name}（项目图标款）` : name;
      const dot = mk('span', 'orb-swatch-dot');
      dot.dataset.orbThumb = id;
      btn.append(dot, mk('span', 'orb-swatch-lb', shortName));
      evOn(btn, 'click', (ev) => {
        ev.stopPropagation();
        selectBuiltinOrbSkin(id, name);
      });
      orbRow.append(btn);
    }
    const popUploadBtn = mkBtn('orb-swatch-btn');
    popUploadBtn.dataset.skinUpload = '1';
    popUploadBtn.title = '选择电脑里的图片作为悬浮球皮肤';
    const upDot = mk('span', 'orb-swatch-dot orb-swatch-upload');
    upDot.innerHTML = UPLOAD_ORB_SVG;
    popUploadBtn.append(upDot, mk('span', 'orb-swatch-lb', '选图'));
    evOn(popUploadBtn, 'click', (ev) => {
      ev.stopPropagation();
      settingsCtrl.closeMenus();
      triggerCustomOrbImagePicker();
    });
    orbRow.append(popUploadBtn);
    skinPickerPopover.append(orbRow);

    skinPickerPopover.append(mk('div', 'skin-menu-divider'));
    skinBallToggleBtn = mk('button', 'skin-ball-toggle is-on');
    skinBallToggleBtn.type = 'button';
    skinBallStatePill = mk('span', 'skin-ball-state', '已开启');
    skinBallToggleBtn.append(mk('span', '', '桌面悬浮球'), skinBallStatePill);
    evOn(skinBallToggleBtn, 'click', (ev) => {
      ev.stopPropagation();
      const snap = appStore.get();
      const cur = snap?.config.show_ball ?? (optShowBall?.checked ?? true);
      const next = !cur;
      setChk(optShowBall, next);
      syncSkinBallToggle(next);
      if (snap) snap.config.show_ball = next;
      void ipc.saveSettings({ show_ball: next }).then(() => {
        toast(next ? '已显示桌面悬浮球' : '已隐藏桌面悬浮球，可随时在皮肤菜单或托盘打开');
      }).catch((e: unknown) => {
        setChk(optShowBall, cur);
        syncSkinBallToggle(cur);
        const latest = appStore.get();
        if (latest) latest.config.show_ball = cur;
        toast(`切换悬浮球失败：${formatIpcError(e)}`);
      });
    });
    skinPickerPopover.append(skinBallToggleBtn);

    skinPickerPopover.append(mk('div', 'skin-menu-divider'));
    const dreamBtn = mkBtn('skin-ball-toggle', '梦境换肤 Prism 工作台 ›');
    dreamBtn.id = 'btn-skin-menu-dreamskin';
    evOn(dreamBtn, 'click', (ev) => {
      ev.stopPropagation();
      openDreamSkinPrism();
    });
    skinPickerPopover.append(dreamBtn);
  }

  evOn(btnSkinPicker, 'click', (ev) => {
    ev.stopPropagation();
    if (!skinPickerPopover) return;
    const willOpen = skinPickerPopover.hidden;
    settingsCtrl.closeMenus();
    if (willOpen) hydrateOrbSkinThumbnails();
    skinPickerPopover.hidden = !willOpen;
    setAttr(btnSkinPicker, 'aria-expanded', String(willOpen));
  });

  const skinGrid = byId('skin-grid');
  if (skinGrid) {
    for (const [id, name] of ORB_SKIN_DEFS) {
      const card = mkBtn('skin-card');
      card.dataset.skin = id;
      card.title = id === 'prism' ? '黑曜光棱（项目图标同款 · 悬停放大预览）' : `${name}（悬停放大预览）`;
      const orbEl = mk('span', 'skin-orb');
      orbEl.dataset.orbThumb = id;
      card.append(orbEl, mk('span', 'skin-name', name));
      evOn(card, 'pointerenter', () => { hoveredOrbSkinId = normalizeOrbSkin(id); syncOrbPreviewStage(); });
      evOn(card, 'focus', () => { hoveredOrbSkinId = normalizeOrbSkin(id); syncOrbPreviewStage(); });
      evOn(card, 'click', () => { hoveredOrbSkinId = null; selectBuiltinOrbSkin(id, name); });
      skinGrid.append(card);
    }
    evOn(skinGrid, 'pointerleave', () => {
      if (hoveredOrbSkinId !== null) { hoveredOrbSkinId = null; syncOrbPreviewStage(); }
    });
    const imgCard = mkBtn('skin-card');
    imgCard.dataset.skinUpload = '1';
    imgCard.title = '选择电脑里的图片作为悬浮球皮肤';
    const imgOrb = mk('span', 'skin-orb skin-orb-upload');
    imgOrb.innerHTML = UPLOAD_ORB_SVG;
    imgCard.append(imgOrb, mk('span', 'skin-name', '本地选图'));
    evOn(imgCard, 'click', () => triggerCustomOrbImagePicker());
    skinGrid.append(imgCard);
  }
  window.setTimeout(hydrateOrbSkinThumbnails, 220);

  const syncWindowBehaviorUi = (behavior: WindowBehavior) => {
    s.wb = behavior;
    const meta = getWindowBehaviorMeta(behavior);
    const btn = buttonById('btn-window-behavior');
    if (btn) {
      btn.replaceChildren(renderWindowBehaviorIcon(behavior));
      btn.title = meta.title;
      btn.classList.toggle('is-active', behavior !== 'normal');
    }
    setTxt('summary-window', meta.label);
    document.querySelectorAll<HTMLButtonElement>('[data-win-behavior]').forEach((b) => {
      const on = b.dataset.winBehavior === behavior;
      b.classList.toggle('active', on);
      setAttr(b, 'aria-pressed', String(on));
    });
  };

  onClick('btn-window-behavior', () => {
    const next = nextWindowBehavior(s.wb);
    syncWindowBehaviorUi(next);
    toast(`窗口模式：${getWindowBehaviorMeta(next).label}`);
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.setWindowBehavior(next), undefined, '切换窗口模式失败');
  });

  document.querySelectorAll<HTMLButtonElement>('[data-win-behavior]').forEach((btn) => {
    evOn(btn, 'click', () => {
      const mode = btn.dataset.winBehavior;
      if (!isWindowBehavior(mode)) return;
      syncWindowBehaviorUi(mode);
      if (isTauriRuntime()) coreCtrl.runSnap(ipc.setWindowBehavior(mode), undefined, '切换窗口模式失败');
    });
  });

  for (const [el, key] of [
    [sliderGlassOpacity, 'glass_opacity'],
    [sliderGlassBlur, 'glass_blur'],
    [sliderUiZoom, 'ui_zoom'],
    [sliderBgOpacity, 'background_opacity'],
  ] as const) {
    if (el) evOn(el, 'input', () => previewAndSaveAppearance({ [key]: Number(el.value) }));
  }
  if (selWindowsBackdrop) {
    evOn(selWindowsBackdrop, 'change', () =>
      previewAndSaveAppearance({ windows_backdrop: selWindowsBackdrop.value === 'blur' ? 'blur' : 'acrylic' }),
    );
  }
  if (inputAccentColor) evOn(inputAccentColor, 'input', () => previewAndSaveAppearance({ accent_color: inputAccentColor.value }));
  onClick('btn-reset-accent', () => previewAndSaveAppearance({ accent_color: null }));

  if (inputBgImage) evOn(inputBgImage, 'click', () => { inputBgImage.value = ''; });
  if (inputBgImage) evOn(inputBgImage, 'change', () => {
    const file = inputBgImage.files?.[0];
    inputBgImage.value = '';
    if (!file) return;
    if (file.size > 12 * 1024 * 1024) return toast('原图请控制在 12MB 以内');
    void compressBgImage(file)
      .then((dataUrl) => {
        if (dataUrl.length > 740 * 1024) return toast('压缩后体积仍偏大，请换一张简洁点的图片');
        if (!isTauriRuntime()) return;
        void ipc.setBackgroundImage(dataUrl).then((snap) => {
          const rev = snap.config.appearance.background_image_rev;
          if (rev) primeBackgroundCache(rev, dataUrl);
          coreCtrl.commit(snap);
          toast('已压缩并应用背景图');
        }).catch(failMsg('保存背景图失败'));
      })
      .catch(failMsg('处理背景图失败'));
  });

  onClick('btn-open-dreamskin', openDreamSkinPrism);

  onClick('btn-clear-bg-image', () => {
    if (inputBgImage) inputBgImage.value = '';
    clearBackgroundCache();
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.setBackgroundImage(null), '已清除自定义背景图', '清除背景图失败');
  });

  onClick('btn-clear-custom-skin', () => {
    localStorage.removeItem(CUSTOM_SKIN_KEY);
    syncCustomSkinButton();
    syncActiveOrbSkinUi(appStore.get()?.config.skin ?? 'prism');
    void ipc.clearBallCustomSkin().catch(failMsg('清除自定义皮肤失败'));
    toast('已恢复内置皮肤');
  });

  evOn(window, 'storage', (e) => {
    if (e.key === CUSTOM_SKIN_KEY) syncCustomSkinButton();
  });

  applyAndSyncAppearance(DEFAULT_APPEARANCE_CONFIG, 'obsidian');
  const disposePrism = installPrismPointerFx(document);
  const disposeGlisse = initGlisseGlass(document);

  registerAppearanceCtrl({
    applyLook: applyAndSyncAppearance,
    applyPreset,
    syncSkinUi: syncActiveOrbSkinUi,
    syncSkinBtn: syncCustomSkinButton,
    syncBallSize: syncBallSizeUi,
    syncBallToggle: syncSkinBallToggle,
    syncWinBehav: syncWindowBehaviorUi,
    pickOrbImg: triggerCustomOrbImagePicker,
    openDreamSkin: openDreamSkinPrism,
    disposeLook: () => {
      disposePreviewOrb();
      disposeGlisse();
      disposePrism();
      if (appearanceSaveTimer !== null) window.clearTimeout(appearanceSaveTimer);
    },
  });
}
