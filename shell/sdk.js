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
    let currentScale = 'normal';
    let currentAlpha = 0.92;
    let currentConfig = null;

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

    function syncVisualTokens(cfg) {
      if (!cfg) return;
      currentSurface = cfg.desktop_mode || currentSurface;
      currentAccent = cfg.accent_preset || 'monochrome';
      currentScale = cfg.ui_scale || 'normal';
      const opacity = Number(cfg.card_opacity ?? 92);
      currentAlpha = Math.max(0.55, Math.min(1, opacity / 100));

      applyAttrToFrames('data-surface', currentSurface);
      applyAttrToFrames('data-accent', currentAccent);
      applyAttrToFrames('data-scale', currentScale);
      applyVarToFrames('--desk-card-alpha', currentAlpha.toFixed(2));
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
          docEl.setAttribute('data-scale', currentScale);
          docEl.style.setProperty('--desk-card-alpha', currentAlpha.toFixed(2));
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
