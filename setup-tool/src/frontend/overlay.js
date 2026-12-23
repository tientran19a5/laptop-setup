  const send = (obj) => window.ipc.postMessage(JSON.stringify(obj));

  const STR = {
    vi: {
      title: 'Mở nhanh',
      pinnedBadge: 'Ghim',
      installedBadge: 'Đã cài',
      collapse: 'Thu gọn',
      openMain: 'Mở Laptop Setup',
      hide: 'Ẩn overlay (Ctrl+Alt+Space)',
      pillTip: 'Kéo để di chuyển • Nhấn để mở',
      empty: 'Chưa có ứng dụng nào sẵn sàng.',
      emptyBtn: 'Mở Laptop Setup',
      missingTip: 'Chưa cài đặt — nhấn để mở trong app',
    },
    en: {
      title: 'Quick Launch',
      pinnedBadge: 'Pinned',
      installedBadge: 'Installed',
      collapse: 'Collapse',
      openMain: 'Open Laptop Setup',
      hide: 'Hide overlay (Ctrl+Alt+Space)',
      pillTip: 'Drag to move • Click to expand',
      empty: 'No apps ready yet.',
      emptyBtn: 'Open Laptop Setup',
      missingTip: 'Not installed — click to view in app',
    },
  };

  let curLang = document.documentElement.lang === 'vi' ? 'vi' : 'en';
  let lastResizeW = 0;
  let lastResizeH = 0;
  let lastGridSig = '';
  let lastLayoutKey = '';

  function T(key) {
    return (STR[curLang] && STR[curLang][key]) || STR.en[key] || key;
  }

  function iconHtmlFor(app) {
    if (app.icon_svg && app.icon_svg.trim().startsWith('<svg')) {
      const uri = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(app.icon_svg);
      return `<img class="tile-icon-img" src="${uri}" width="24" height="24" alt="" draggable="false" />`;
    }
    return `<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="#33d097" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"></path></svg>`;
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function scheduleResize() {
    requestAnimationFrame(() => {
      const root = document.getElementById('overlay-root');
      if (!root) return;
      const rect = root.getBoundingClientRect();
      const w = Math.ceil(rect.width);
      const h = Math.ceil(rect.height);
      if (w < 10 || h < 10) return;
      if (Math.abs(w - lastResizeW) >= 1 || Math.abs(h - lastResizeH) >= 1) {
        lastResizeW = w;
        lastResizeH = h;
        send({ cmd: 'resize', width: w, height: h });
      }
    });
  }

  function applyStaticLabels(state) {
    document.getElementById('dock-title').textContent = T('title');
    const badge = document.getElementById('dock-badge');
    const apps = Array.isArray(state.apps) ? state.apps : [];
    if (apps.length > 0) {
      badge.style.display = '';
      badge.textContent = `${state.using_fallback ? T('installedBadge') : T('pinnedBadge')} · ${apps.length}`;
    } else {
      badge.style.display = 'none';
    }
    document.getElementById('btn-collapse').title = T('collapse');
    document.getElementById('btn-open-main').title = T('openMain');
    document.getElementById('btn-hide-overlay').title = T('hide');
    document.getElementById('pill-shell').title = T('pillTip');
    document.getElementById('dock-empty-text').textContent = T('empty');
    document.getElementById('btn-empty-open').textContent = T('emptyBtn');
  }

  window.__applyOverlayState = (state) => {
    curLang = state.lang === 'vi' ? 'vi' : 'en';
    document.documentElement.lang = curLang;
    document.documentElement.dataset.theme = state.theme === 'light' ? 'light' : 'dark';

    if (typeof state.max_grid_height === 'number' && state.max_grid_height >= 120) {
      document.documentElement.style.setProperty('--grid-max-h', Math.round(state.max_grid_height) + 'px');
    }

    const pill = document.getElementById('pill-shell');
    const dock = document.getElementById('dock-shell');
    const collapsed = !!state.collapsed;
    pill.style.display = collapsed ? 'inline-flex' : 'none';
    dock.style.display = collapsed ? 'none' : 'flex';

    applyStaticLabels(state);

    const apps = Array.isArray(state.apps) ? state.apps : [];
    const grid = document.getElementById('dock-grid');
    const empty = document.getElementById('dock-empty');

    if (apps.length === 0) {
      grid.style.display = 'none';
      empty.style.display = 'flex';
      lastGridSig = 'empty';
    } else {
      empty.style.display = 'none';
      grid.style.display = 'grid';
      const cols = Math.max(1, Math.min(4, apps.length));
      grid.style.setProperty('--cols', String(cols));

      const sig = `${curLang}|` + apps.map((a) => `${a.app_id}:${a.installed ? '1' : '0'}`).join(',');
      if (sig !== lastGridSig) {
        lastGridSig = sig;
        grid.innerHTML = '';
        for (const app of apps) {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'dock-tile' + (app.installed ? '' : ' is-missing');
          btn.title = app.installed ? app.name : `${app.name} — ${T('missingTip')}`;
          btn.innerHTML = `
            <span class="tile-icon" aria-hidden="true">${iconHtmlFor(app)}</span>
            <span class="tile-label">${escapeHtml(app.name)}</span>
          `;
          btn.addEventListener('click', () => {
            if (app.installed) {
              btn.classList.remove('launching');
              void btn.offsetWidth;
              btn.classList.add('launching');
              setTimeout(() => btn.classList.remove('launching'), 440);
              send({ cmd: 'launch_app', app_id: app.app_id });
            } else {
              send({ cmd: 'open_main_app', focus_app_id: app.app_id });
            }
          });
          grid.appendChild(btn);
        }
      }
    }

    const maxGridH = (typeof state.max_grid_height === 'number' && state.max_grid_height >= 120)
      ? Math.round(state.max_grid_height)
      : 348;
    const layoutKey = `${collapsed ? '1' : '0'}|${maxGridH}|${lastGridSig}|${apps.length}`;
    if (layoutKey !== lastLayoutKey) {
      lastLayoutKey = layoutKey;
      scheduleResize();
    }
  };

  // Dragging expanded dock header
  document.getElementById('dock-head').addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    if (e.target.closest('button')) return;
    e.preventDefault();
    send({ cmd: 'start_drag' });
  });

  // Collapsed pill: drag if moved >= 5px, expand on click
  const pillEl = document.getElementById('pill-shell');
  let pillDown = false;
  let pillDragged = false;
  let pillStartX = 0;
  let pillStartY = 0;
  pillEl.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    pillDown = true;
    pillDragged = false;
    pillStartX = e.screenX;
    pillStartY = e.screenY;
  });
  window.addEventListener('pointermove', (e) => {
    if (!pillDown || pillDragged) return;
    if (Math.hypot(e.screenX - pillStartX, e.screenY - pillStartY) >= 5) {
      pillDragged = true;
      pillDown = false;
      send({ cmd: 'start_drag' });
    }
  });
  window.addEventListener('pointerup', () => {
    if (!pillDown) return;
    pillDown = false;
    if (!pillDragged) {
      send({ cmd: 'set_collapsed', collapsed: false });
    }
  });
  window.addEventListener('pointercancel', () => {
    pillDown = false;
    pillDragged = false;
  });

  document.getElementById('btn-collapse').addEventListener('click', () => {
    send({ cmd: 'set_collapsed', collapsed: true });
  });
  document.getElementById('btn-open-main').addEventListener('click', () => {
    send({ cmd: 'open_main_app', focus_app_id: null });
  });
  document.getElementById('btn-empty-open').addEventListener('click', () => {
    send({ cmd: 'open_main_app', focus_app_id: null });
  });
  document.getElementById('btn-hide-overlay').addEventListener('click', () => {
    send({ cmd: 'hide_overlay' });
  });

  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', () => send({ cmd: 'ready' }));
  } else {
    send({ cmd: 'ready' });
  }
