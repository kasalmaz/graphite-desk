(() => {
  const isShellRoot = window.parent === window;

  if (isShellRoot) {
    const pending = new Map();
    const subscribers = new Set();
    let reqCounter = 0;
    let lastTick = {
      paused: false,
      media: {
        has_session: false,
        title: '',
        artist: '',
        album: '',
        is_playing: false,
        position_sec: 0,
        duration_sec: 0,
        cover_data_url: null
      },
      system: {
        cpu_percent: 0,
        ram_percent: 0,
        ram_used_gb: 0,
        ram_total_gb: 0,
        uptime_minutes: 0,
        is_muted: false,
        volume_percent: 0,
        disks: [],
        battery_percent: null,
        battery_charging: false
      },
      clipboard: [],
      iconsHidden: true
    };
    let currentSurface = 'cutout';
    let currentAccent = 'monochrome';
    let currentTone = 'dark';
    let currentScale = 'normal';
    let currentAlpha = 0.92;
    let currentConfig = null;
    let currentThemeVars = {};

    const THEME_PRESETS = {
      graphite: { preset: 'graphite', tone: 'dark', accent_hue: 255, accent_chroma: 0, accent_lightness: 93, surface_tint: 0, border_strength: 45, accent_borders: false },
      oled: { preset: 'oled', tone: 'oled', accent_hue: 255, accent_chroma: 0, accent_lightness: 94, surface_tint: 0, border_strength: 35, accent_borders: false },
      light: { preset: 'light', tone: 'light', accent_hue: 255, accent_chroma: 0, accent_lightness: 24, surface_tint: 0, border_strength: 45, accent_borders: false },
      steel: { preset: 'steel', tone: 'dark', accent_hue: 235, accent_chroma: 36, accent_lightness: 81, surface_tint: 22, border_strength: 45, accent_borders: false },
      amber: { preset: 'amber', tone: 'dark', accent_hue: 72, accent_chroma: 46, accent_lightness: 83, surface_tint: 18, border_strength: 45, accent_borders: false },
      moss: { preset: 'moss', tone: 'dark', accent_hue: 148, accent_chroma: 34, accent_lightness: 79, surface_tint: 20, border_strength: 45, accent_borders: false },
      oxide: { preset: 'oxide', tone: 'dark', accent_hue: 26, accent_chroma: 48, accent_lightness: 75, surface_tint: 20, border_strength: 45, accent_borders: false }
    };

    function clampNum(v, min, max, fallback) {
      const n = Number(v);
      if (!Number.isFinite(n)) return fallback;
      return Math.max(min, Math.min(max, n));
    }

    function srgbToLinear(c) {
      const v = c / 255;
      return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
    }

    function linearToSrgb(c) {
      const clamped = Math.max(0, Math.min(1, c));
      const v = clamped <= 0.0031308 ? 12.92 * clamped : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
      return Math.max(0, Math.min(255, Math.round(v * 255)));
    }

    function rgbToOklch(r, g, b) {
      const lr = srgbToLinear(r);
      const lg = srgbToLinear(g);
      const lb = srgbToLinear(b);
      const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb);
      const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb);
      const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb);
      const L = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
      const a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
      const bv = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
      const C = Math.hypot(a, bv);
      let H = (Math.atan2(bv, a) * 180) / Math.PI;
      if (H < 0) H += 360;
      return {
        l: Math.round(clampNum(L * 100, 0, 100, 50)),
        c: Math.round(clampNum((C / 0.22) * 100, 0, 100, 0)),
        h: Math.round(H) % 360
      };
    }

    function oklchToRgb(lPct, cPct, hDeg) {
      const L = clampNum(lPct, 0, 100, 90) / 100;
      const C = (clampNum(cPct, 0, 100, 0) / 100) * 0.22;
      const rad = (Number(hDeg || 0) * Math.PI) / 180;
      const a = C * Math.cos(rad);
      const b = C * Math.sin(rad);
      const l_ = L + 0.3963377774 * a + 0.2158037573 * b;
      const m_ = L - 0.1055613458 * a - 0.0638541728 * b;
      const s_ = L - 0.0894841775 * a - 1.2914855480 * b;
      const l = l_ * l_ * l_;
      const m = m_ * m_ * m_;
      const s = s_ * s_ * s_;
      const lr = +4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s;
      const lg = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s;
      const lb = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s;
      return [linearToSrgb(lr), linearToSrgb(lg), linearToSrgb(lb)];
    }

    function oklchToHex(lPct, cPct, hDeg) {
      const [r, g, b] = oklchToRgb(lPct, cPct, hDeg);
      return '#' + [r, g, b].map((x) => x.toString(16).padStart(2, '0')).join('');
    }

    function hexToOklch(hexStr) {
      const clean = String(hexStr || '').trim().replace(/^#/, '');
      if (!/^[0-9a-fA-F]{6}$/.test(clean)) return null;
      const r = parseInt(clean.slice(0, 2), 16);
      const g = parseInt(clean.slice(2, 4), 16);
      const b = parseInt(clean.slice(4, 6), 16);
      return rgbToOklch(r, g, b);
    }

    function normalizeTheme(raw, legacyAccentPreset = 'monochrome') {
      if (!raw || typeof raw !== 'object') {
        if (legacyAccentPreset === 'steel') return { ...THEME_PRESETS.steel };
        if (legacyAccentPreset === 'amber') return { ...THEME_PRESETS.amber };
        if (legacyAccentPreset === 'warm') {
          return {
            preset: 'custom',
            tone: 'dark',
            accent_hue: 75,
            accent_chroma: 14,
            accent_lightness: 88,
            surface_tint: 10,
            border_strength: 45,
            accent_borders: false
          };
        }
        return { ...THEME_PRESETS.graphite };
      }

      const validPresets = new Set(['graphite', 'oled', 'light', 'steel', 'amber', 'moss', 'oxide', 'wallpaper', 'custom']);
      const preset = validPresets.has(raw.preset) ? raw.preset : 'graphite';
      const tone = ['dark', 'oled', 'light'].includes(raw.tone) ? raw.tone : 'dark';
      return {
        preset,
        tone,
        accent_hue: ((Math.round(Number(raw.accent_hue ?? 255)) % 360) + 360) % 360,
        accent_chroma: Math.round(clampNum(raw.accent_chroma, 0, 100, 0)),
        accent_lightness: Math.round(clampNum(raw.accent_lightness, 30, 96, 93)),
        surface_tint: Math.round(clampNum(raw.surface_tint, 0, 100, 0)),
        border_strength: Math.round(clampNum(raw.border_strength, 0, 100, 45)),
        accent_borders: Boolean(raw.accent_borders)
      };
    }

    function computeThemeVars(rawTheme, surface = 'cutout', cardOpacity = 92) {
      const t = normalizeTheme(rawTheme);
      const alpha = clampNum(cardOpacity, 55, 100, 92) / 100;
      const hasColor = t.accent_chroma > 0;
      const hue = hasColor ? t.accent_hue : 255;
      const chromaAbs = (t.accent_chroma / 100) * 0.22;
      const tintFactor = hasColor ? Math.min(1, t.accent_chroma / 35 + 0.35) : 0;
      const surfC = (t.surface_tint / 100) * 0.042 * tintFactor;
      const neutralC = t.tone === 'oled' ? 0.002 : 0.005;
      const sc = (hasColor && t.surface_tint > 0 ? surfC + 0.003 : neutralC).toFixed(4);
      const bNorm = t.border_strength / 100;

      const isLight = t.tone === 'light';
      const isOled = t.tone === 'oled';
      const isAcrylic = surface === 'acrylic_full';
      const isMatte = surface === 'matte_full';

      const cardAlpha = isAcrylic ? alpha * 0.80 : isMatte ? alpha * 0.96 : alpha;
      const deepAlpha = isAcrylic ? alpha * 0.85 : alpha * 0.98;
      const hoverAlpha = isAcrylic ? 0.88 : 0.96;
      const drawerAlpha = isAcrylic ? 0.88 : 0.96;

      let lBase, lIsland, lDeep, lHover, lActive, lDrawer;
      let ink, ink2, muted, danger;
      if (isLight) {
        lBase = 91;
        lIsland = isAcrylic ? 95 : 96;
        lDeep = 91.5;
        lHover = 88.5;
        lActive = 84.5;
        lDrawer = 95;
        ink = `oklch(16% 0.006 ${hue})`;
        ink2 = `oklch(31% 0.008 ${hue})`;
        muted = `oklch(48% 0.008 ${hue})`;
        danger = 'oklch(52% 0.18 25)';
      } else if (isOled) {
        lBase = 4;
        lIsland = isAcrylic ? 7.5 : 8.5;
        lDeep = 5.5;
        lHover = 14;
        lActive = 18.5;
        lDrawer = 7.5;
        ink = `oklch(96% 0.003 ${hue})`;
        ink2 = `oklch(82% 0.005 ${hue})`;
        muted = `oklch(62% 0.006 ${hue})`;
        danger = 'oklch(69% 0.14 25)';
      } else {
        lBase = 11.5;
        lIsland = isAcrylic ? 14 : isMatte ? 16.5 : 15.5;
        lDeep = isAcrylic ? 11.5 : isMatte ? 13 : 12.5;
        lHover = isAcrylic ? 19 : isMatte ? 20.5 : 20;
        lActive = isAcrylic ? 23 : isMatte ? 24.5 : 24;
        lDrawer = isAcrylic ? 14 : isMatte ? 15 : 14.5;
        ink = `oklch(95% 0.003 ${hue})`;
        ink2 = `oklch(81% 0.005 ${hue})`;
        muted = `oklch(63% 0.006 ${hue})`;
        danger = 'oklch(69% 0.14 25)';
      }

      let edgeColor;
      if (t.accent_borders && hasColor) {
        const edgeL = isLight ? Math.max(36, Math.min(62, t.accent_lightness)) : Math.max(44, Math.min(82, t.accent_lightness * 0.8));
        const edgeC = Math.min(0.16, Math.max(0.015, chromaAbs * 0.82));
        const edgeA = 0.18 + bNorm * 0.44;
        edgeColor = `oklch(${edgeL.toFixed(1)}% ${edgeC.toFixed(4)} ${hue} / ${edgeA.toFixed(3)})`;
      } else if (isLight) {
        edgeColor = `oklch(24% ${sc} ${hue} / ${(0.06 + bNorm * 0.22).toFixed(3)})`;
      } else if (isMatte) {
        edgeColor = `oklch(100% 0 0 / ${(0.025 + bNorm * 0.11).toFixed(3)})`;
      } else if (isAcrylic) {
        edgeColor = `oklch(100% 0 0 / ${(0.04 + bNorm * 0.15).toFixed(3)})`;
      } else {
        const edgeL = isOled ? 28 : 26;
        edgeColor = `oklch(${edgeL}% ${sc} ${hue} / ${(0.35 + bNorm * 0.65).toFixed(3)})`;
      }

      const divider = isLight
        ? `oklch(18% 0.005 ${hue} / ${(0.04 + bNorm * 0.10).toFixed(3)})`
        : `oklch(100% 0 0 / ${(0.03 + bNorm * 0.09).toFixed(3)})`;
      const specular = isLight
        ? `oklch(100% 0 0 / ${(0.40 + bNorm * 0.35).toFixed(3)})`
        : isAcrylic
          ? `oklch(100% 0 0 / ${(0.06 + bNorm * 0.16).toFixed(3)})`
          : `oklch(100% 0 0 / ${(0.03 + bNorm * 0.11).toFixed(3)})`;

      const accent = `oklch(${t.accent_lightness}% ${chromaAbs.toFixed(4)} ${hue})`;
      const accentInk = t.accent_lightness >= 66
        ? `oklch(13% ${(chromaAbs * 0.15).toFixed(4)} ${hue})`
        : `oklch(97% ${(chromaAbs * 0.08).toFixed(4)} ${hue})`;
      const steelL = isLight
        ? Math.max(32, Math.min(54, t.accent_lightness + 12))
        : Math.max(58, Math.min(84, t.accent_lightness - 10));
      const steel = `oklch(${steelL}% ${(chromaAbs * 0.72 + (hasColor ? 0.01 : 0.02)).toFixed(4)} ${hue})`;
      const focus = `oklch(${isLight ? 35 : 90}% ${(chromaAbs * 0.35).toFixed(4)} ${hue})`;

      let canvas = 'transparent';
      if (isAcrylic) {
        canvas = "url('/api/wallpaper') center center / cover no-repeat var(--desk-canvas-base)";
      } else if (isMatte) {
        if (isLight) {
          canvas = `radial-gradient(circle at 68% 40%, oklch(96% ${sc} ${hue}) 0%, oklch(91% ${sc} ${hue}) 60%, oklch(86% ${sc} ${hue}) 100%)`;
        } else if (isOled) {
          canvas = `radial-gradient(circle at 68% 40%, oklch(7% ${sc} ${hue}) 0%, oklch(3% ${sc} ${hue}) 65%, oklch(1.5% ${sc} ${hue}) 100%)`;
        } else {
          canvas = `radial-gradient(circle at 68% 40%, oklch(16% ${sc} ${hue}) 0%, oklch(11.5% ${sc} ${hue}) 58%, oklch(9% ${sc} ${hue}) 100%)`;
        }
      }

      const blur = isAcrylic ? 'blur(22px) saturate(118%)' : isMatte ? 'blur(16px)' : 'none';

      return {
        tone: t.tone,
        vars: {
          '--desk-card-alpha': alpha.toFixed(2),
          '--desk-canvas-base': `oklch(${lBase}% ${sc} ${hue})`,
          '--desk-canvas': canvas,
          '--desk-island': `oklch(${lIsland}% ${sc} ${hue} / ${cardAlpha.toFixed(3)})`,
          '--desk-island-deep': `oklch(${lDeep}% ${sc} ${hue} / ${deepAlpha.toFixed(3)})`,
          '--desk-island-hover': `oklch(${lHover}% ${sc} ${hue} / ${hoverAlpha})`,
          '--desk-island-active': `oklch(${lActive}% ${sc} ${hue} / 0.98)`,
          '--desk-drawer': `oklch(${lDrawer}% ${sc} ${hue} / ${drawerAlpha})`,
          '--desk-ink': ink,
          '--desk-ink-2': ink2,
          '--desk-muted': muted,
          '--desk-edge': edgeColor,
          '--desk-specular': specular,
          '--desk-divider': divider,
          '--desk-accent': accent,
          '--desk-accent-ink': accentInk,
          '--desk-steel': steel,
          '--desk-focus': focus,
          '--desk-danger': danger,
          '--desk-blur': blur
        }
      };
    }

    function encodeThemeCode(theme, cardOpacity = 92) {
      const t = normalizeTheme(theme);
      const payload = { ...t, o: Math.round(clampNum(cardOpacity, 55, 100, 92)) };
      const bytes = new TextEncoder().encode(JSON.stringify(payload));
      let bin = '';
      bytes.forEach((b) => { bin += String.fromCharCode(b); });
      return 'GD1:' + btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
    }

    function decodeThemeCode(str) {
      try {
        const clean = String(str || '').trim();
        if (!clean.startsWith('GD1:')) return null;
        let b64 = clean.slice(4).replace(/-/g, '+').replace(/_/g, '/');
        while (b64.length % 4) b64 += '=';
        const bin = atob(b64);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        const data = JSON.parse(new TextDecoder().decode(bytes));
        if (!data || typeof data !== 'object') return null;
        return {
          theme: normalizeTheme(data),
          card_opacity: Math.round(clampNum(data.o, 55, 100, 92))
        };
      } catch (_) {
        return null;
      }
    }

    window.__deskTheme = {
      PRESETS: THEME_PRESETS,
      rgbToOklch,
      oklchToRgb,
      oklchToHex,
      hexToOklch,
      normalizeTheme,
      computeThemeVars,
      encodeThemeCode,
      decodeThemeCode
    };

    function callNative(widgetId, action, payload = {}) {
      return new Promise((resolve) => {
        const reqId = `req_${++reqCounter}_${Date.now()}`;
        pending.set(reqId, resolve);
        if (window.ipc && typeof window.ipc.postMessage === 'function') {
          window.ipc.postMessage(JSON.stringify({ reqId, widgetId, action, payload }));
        } else {
          pending.delete(reqId);
          resolve({ ok: false, error: 'IPC unavailable' });
        }
      });
    }

    function applyAttrToFrames(attr, val) {
      document.documentElement.setAttribute(attr, val);
      document.querySelectorAll('iframe.widget-frame').forEach((frame) => {
        try {
          frame.contentDocument?.documentElement?.setAttribute(attr, val);
        } catch (_) {}
      });
    }

    function applyVarToFrames(name, val) {
      document.documentElement.style.setProperty(name, val);
      document.querySelectorAll('iframe.widget-frame').forEach((frame) => {
        try {
          frame.contentDocument?.documentElement?.style?.setProperty(name, val);
        } catch (_) {}
      });
    }

    function applyVarsToEl(docEl, vars) {
      if (!docEl || !vars) return;
      Object.entries(vars).forEach(([k, v]) => {
        docEl.style.setProperty(k, v);
      });
    }

    function applyThemeToFrames() {
      document.documentElement.setAttribute('data-tone', currentTone);
      applyVarsToEl(document.documentElement, currentThemeVars);
      document.querySelectorAll('iframe.widget-frame').forEach((frame) => {
        try {
          const docEl = frame.contentDocument?.documentElement;
          if (!docEl) return;
          docEl.setAttribute('data-tone', currentTone);
          applyVarsToEl(docEl, currentThemeVars);
        } catch (_) {}
      });
    }

    function syncVisualTokens(cfg) {
      if (!cfg) return;
      currentSurface = cfg.desktop_mode || currentSurface;
      currentAccent = cfg.accent_preset || 'monochrome';
      currentScale = cfg.ui_scale || 'normal';
      const opacity = Number(cfg.card_opacity ?? 92);
      currentAlpha = Math.max(0.55, Math.min(1, opacity / 100));

      const theme = normalizeTheme(cfg.theme, currentAccent);
      const computed = computeThemeVars(theme, currentSurface, opacity);
      currentTone = computed.tone;
      currentThemeVars = computed.vars;

      applyAttrToFrames('data-surface', currentSurface);
      applyAttrToFrames('data-accent', currentAccent);
      applyAttrToFrames('data-scale', currentScale);
      applyThemeToFrames();
    }

    window.__deskResolve = (reqId, data) => {
      const fn = pending.get(reqId);
      if (fn) {
        pending.delete(reqId);
        fn(data);
      }
    };

    window.__deskDispatch = (event, data) => {
      if (event === 'tick' && data) {
        if (typeof data.paused === 'boolean') {
          applyAttrToFrames('data-paused', data.paused ? 'true' : 'false');
        }
        if (!data.paused) {
          lastTick = data;
        }
      }
      if (event === 'surface' && data?.mode) {
        currentSurface = data.mode;
        applyAttrToFrames('data-surface', currentSurface);
        if (currentConfig) {
          const computed = computeThemeVars(currentConfig.theme, currentSurface, currentConfig.card_opacity);
          currentTone = computed.tone;
          currentThemeVars = computed.vars;
          applyThemeToFrames();
        }
      }
      if (event === 'config' && data) {
        currentConfig = data;
        syncVisualTokens(data);
      }
      subscribers.forEach((cb) => {
        try {
          cb(event, data);
        } catch (_) {}
      });
    };

    window.__deskHost = {
      callNative,
      subscribe(cb) {
        subscribers.add(cb);
        cb('tick', lastTick);
        cb('surface', { mode: currentSurface });
        if (currentConfig) cb('config', currentConfig);
        return () => subscribers.delete(cb);
      },
      getSurface() {
        return currentSurface;
      },
      setSurfaceLocal(mode) {
        currentSurface = mode;
        applyAttrToFrames('data-surface', currentSurface);
        if (currentConfig) {
          const computed = computeThemeVars(currentConfig.theme, currentSurface, currentConfig.card_opacity);
          currentTone = computed.tone;
          currentThemeVars = computed.vars;
          applyThemeToFrames();
        }
      },
      getConfig() {
        return currentConfig;
      },
      setConfigLocal(cfg) {
        currentConfig = cfg;
        syncVisualTokens(cfg);
        subscribers.forEach((cb) => {
          try {
            cb('config', cfg);
          } catch (_) {}
        });
      },
      syncFrameVisuals(frame) {
        try {
          const docEl = frame?.contentDocument?.documentElement;
          if (!docEl) return;
          docEl.setAttribute('data-surface', currentSurface);
          docEl.setAttribute('data-accent', currentAccent);
          docEl.setAttribute('data-tone', currentTone);
          docEl.setAttribute('data-scale', currentScale);
          docEl.style.setProperty('--desk-card-alpha', currentAlpha.toFixed(2));
          applyVarsToEl(docEl, currentThemeVars);
        } catch (_) {}
      },
      getLastTick() {
        return lastTick;
      },
      emit(event, data) {
        subscribers.forEach((cb) => {
          try {
            cb(event, data);
          } catch (_) {}
        });
      }
    };

    document.documentElement.setAttribute('data-surface', currentSurface);
    document.documentElement.setAttribute('data-accent', currentAccent);
    document.documentElement.setAttribute('data-scale', currentScale);
    document.documentElement.style.setProperty('--desk-card-alpha', currentAlpha.toFixed(2));
    return;
  }

  // Контекст внутри виджета (iframe)
  const host = window.parent.__deskHost;
  const params = new URLSearchParams(window.location.search);
  const pathParts = window.location.pathname.split('/').filter(Boolean);
  const widgetId = params.get('widgetId') || (pathParts[0] === 'widgets' ? pathParts[1] : 'unknown');

  if (host) {
    host.syncFrameVisuals(window.frameElement);
    document.addEventListener('contextmenu', (e) => {
      if (e.target && (e.target.tagName === 'INPUT' || e.target.tagName === 'TEXTAREA')) return;
      if (e.target && e.target.closest && e.target.closest('[data-own-context="true"]')) return;
      e.preventDefault();
      const rect = window.frameElement ? window.frameElement.getBoundingClientRect() : { left: 0, top: 0 };
      window.parent.postMessage(
        {
          type: 'desk:contextmenu',
          x: Math.round(rect.left + e.clientX),
          y: Math.round(rect.top + e.clientY)
        },
        '*'
      );
    });
  }

  const tickCbs = new Set();
  const mediaCbs = new Set();
  const systemCbs = new Set();
  const clipboardCbs = new Set();
  const surfaceCbs = new Set();
  const configCbs = new Set();
  const settingsCbs = new Set();
  const desktopItemsCbs = new Set();
  const shelfChangedCbs = new Set();
  const audioCbs = new Set();

  function getWidgetSettingsFromConfig(cfg) {
    return (cfg && cfg.widgets && cfg.widgets[widgetId] && cfg.widgets[widgetId].settings) || {};
  }

  if (host) {
    host.subscribe((event, data) => {
      if (event === 'tick' && data) {
        if (data.paused) return;
        tickCbs.forEach((cb) => cb(data));
        if (data.media) mediaCbs.forEach((cb) => cb(data.media));
        if (data.system) systemCbs.forEach((cb) => cb(data.system));
        if (Array.isArray(data.clipboard)) clipboardCbs.forEach((cb) => cb(data.clipboard));
      } else if (event === 'surface' && data?.mode) {
        document.documentElement.setAttribute('data-surface', data.mode);
        surfaceCbs.forEach((cb) => cb(data.mode));
      } else if (event === 'icons' && typeof data?.iconsHidden === 'boolean') {
        const current = host.getLastTick();
        tickCbs.forEach((cb) => cb({ ...current, iconsHidden: data.iconsHidden }));
      } else if (event === 'config' && data) {
        configCbs.forEach((cb) => cb(data));
        const ws = getWidgetSettingsFromConfig(data);
        settingsCbs.forEach((cb) => cb(ws));
      } else if (event === 'desktop_items_changed') {
        desktopItemsCbs.forEach((cb) => cb());
      } else if (event === 'shelf_changed') {
        shelfChangedCbs.forEach((cb) => cb());
      } else if (event === 'audio' && data) {
        audioCbs.forEach((cb) => cb(data));
      }
    });
  }

  window.DeskAPI = {
    widgetId,
    onTick(cb) {
      tickCbs.add(cb);
      if (host) cb(host.getLastTick());
      return () => tickCbs.delete(cb);
    },
    onMedia(cb) {
      mediaCbs.add(cb);
      if (host) cb(host.getLastTick().media);
      return () => mediaCbs.delete(cb);
    },
    onSystem(cb) {
      systemCbs.add(cb);
      if (host) cb(host.getLastTick().system);
      return () => systemCbs.delete(cb);
    },
    onClipboard(cb) {
      clipboardCbs.add(cb);
      if (host) cb(host.getLastTick().clipboard || []);
      return () => clipboardCbs.delete(cb);
    },
    onSurface(cb) {
      surfaceCbs.add(cb);
      if (host) cb(host.getSurface());
      return () => surfaceCbs.delete(cb);
    },
    onConfig(cb) {
      configCbs.add(cb);
      if (host && host.getConfig()) cb(host.getConfig());
      return () => configCbs.delete(cb);
    },
    onSettings(cb) {
      settingsCbs.add(cb);
      if (host && host.getConfig()) cb(getWidgetSettingsFromConfig(host.getConfig()));
      return () => settingsCbs.delete(cb);
    },
    getSettings() {
      return host ? getWidgetSettingsFromConfig(host.getConfig()) : {};
    },
    saveSettings(patch) {
      window.parent.postMessage({ type: 'desk:update-widget-settings', widgetId, patch }, '*');
    },
    onDesktopItemsChanged(cb) {
      desktopItemsCbs.add(cb);
      return () => desktopItemsCbs.delete(cb);
    },
    onShelfChanged(cb) {
      shelfChangedCbs.add(cb);
      return () => shelfChangedCbs.delete(cb);
    },
    onAudio(cb) {
      audioCbs.add(cb);
      return () => audioCbs.delete(cb);
    },
    media: {
      playPause: () => host.callNative(widgetId, 'media.playPause'),
      next: () => host.callNative(widgetId, 'media.next'),
      prev: () => host.callNative(widgetId, 'media.prev'),
      seek: (positionSec) => host.callNative(widgetId, 'media.seek', { positionSec })
    },
    system: {
      toggleMute: () => host.callNative(widgetId, 'system.toggleMute'),
      setVolume: (volume) => host.callNative(widgetId, 'system.setVolume', { volume })
    },
    clipboard: {
      copy: (text) => host.callNative(widgetId, 'clipboard.copy', { text })
    },
    shelf: {
      list: () => host.callNative(widgetId, 'shelf.list'),
      addFile: (name, dataBase64) => host.callNative(widgetId, 'shelf.addFile', { name, dataBase64 }),
      addText: (text) => host.callNative(widgetId, 'shelf.addText', { text }),
      copy: (id) => host.callNative(widgetId, 'shelf.copy', { id }),
      cut: (id) => host.callNative(widgetId, 'shelf.cut', { id }),
      rename: (id, name) => host.callNative(widgetId, 'shelf.rename', { id, name }),
      paste: () => host.callNative(widgetId, 'shelf.paste'),
      open: (id) => host.callNative(widgetId, 'shelf.open', { id }),
      reveal: (id) => host.callNative(widgetId, 'shelf.reveal', { id }),
      remove: (id) => host.callNative(widgetId, 'shelf.remove', { id }),
      clear: () => host.callNative(widgetId, 'shelf.clear')
    },
    explorer: {
      reveal: (path) => host.callNative(widgetId, 'explorer.reveal', { path }),
      openWidgetsDir: () => host.callNative(widgetId, 'explorer.openWidgetsDir')
    },
    storage: {
      async get(fallback = {}) {
        const res = await host.callNative(widgetId, 'storage.get');
        const data = res?.data;
        if (!data || (typeof data === 'object' && !Array.isArray(data) && Object.keys(data).length === 0)) {
          return fallback;
        }
        return data;
      },
      set: (data) => host.callNative(widgetId, 'storage.set', { data })
    },
    exec: {
      open: (target) => host.callNative(widgetId, 'shell.open', { target }),
      run: (cmd, args = []) => host.callNative(widgetId, 'shell.run', { cmd, args })
    },
    config: {
      get: () => host.callNative(widgetId, 'config.get'),
      save: (config) => host.callNative(widgetId, 'config.save', { config })
    },
    desktop: {
      toggleIcons: () => host.callNative(widgetId, 'desktop.toggleIcons'),
      setSurface: (mode) => host.callNative(widgetId, 'desktop.setSurface', { mode }),
      reload: () => host.callNative(widgetId, 'widgets.reload'),
      openSettings: (tab = 'appearance', focusWidgetId = null) =>
        window.parent.postMessage({ type: 'desk:open-settings', tab, focusWidgetId }, '*'),
      enterEditMode: () => window.parent.postMessage({ type: 'desk:enter-edit' }, '*'),
      requestRegions: () => window.parent.postMessage({ type: 'desk:sync-regions' }, '*'),
      quit: () => host.callNative(widgetId, 'desktop.quit')
    },
    dock: {
      setExpanded(open) {
        window.parent.postMessage({ type: 'desk:dock-expand', open: Boolean(open) }, '*');
      }
    }
  };
})();
