  // ---------------------------------------------------------------- state
  let latestState = { apps: [], logs: [], winget_checked: false, winget_version: null };
  let activeView = 'setup';
  let pinPickerOpen = false;
  let activeFilter = 'all';
  let searchQuery = '';
  const selectedIds = new Set();
  const autoCheckDecided = new Set();
  const prevStatusById = new Map();
  const prevErrorById = new Map();
  const expandedIds = new Set();
  const isLockedStatus = (k) => k === 'installing' || k === 'queued' || k === 'uninstalling' || k === 'queued_uninstall';
  const isBusyStatus = (k) => k === 'checking' || isLockedStatus(k);
  const isInstalledTabGroup = (k) => k === 'installed' || k === 'uninstalling' || k === 'queued_uninstall';
  const TRASH_SVG = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18"></path><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"></path><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"></path></svg>';
  const focusedInputs = new Set();
  const userEditedInputs = new Set();
  const focusedGitInputs = new Set();
  const userEditedGitInputs = new Set();
  let lastGitSavedSeq = 0;
  let gitSavedFlashUntil = 0;
  const focusedTermInputs = new Set();
  const userEditedTermInputs = new Set();
  let lastTermSavedSeq = 0;
  let termSavedFlashUntil = 0;
  let lastLogSeq = -1;
  let focusedWizDir = false;
  let userEditedWizDir = false;
  const splashStart = performance.now();
  let splashDone = false;

  function updateSplash(apps) {
    if (splashDone) return;
    const total = apps.length;
    const scanned = apps.filter((a) => a.status_kind !== 'checking').length;
    document.getElementById('splash-status').textContent =
      total > 0 ? `${T('splash')} (${scanned}/${total})` : T('splash');
    if (total > 0 && scanned === total) {
      splashDone = true;
      const wait = Math.max(0, 650 - (performance.now() - splashStart));
      setTimeout(() => document.getElementById('splash').classList.add('hidden'), wait);
    }
  }

  function iconHtmlFor(app) {
    if (app.icon_svg && app.icon_svg.trim().startsWith('<svg')) {
      const uri = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(app.icon_svg);
      return `<img class="app-logo-img" src="${uri}" width="20" height="20" alt="" draggable="false" />`;
    }
    return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#33d097" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
      <path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"></path>
    </svg>`;
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function ensureRowDom(app) {
    const id = app.app_id;
    let item = document.getElementById('row-' + id);
    if (item) return item;

    item = document.createElement('div');
    item.className = 'row-item';
    item.id = 'row-' + id;
    item.innerHTML = `
      <div class="row-summary" id="sum-${id}">
        <div class="chk-wrap" id="chk-wrap-${id}">
          <input id="chk-${id}" class="chk" type="checkbox" />
        </div>
        <div class="cell-app">
          <div class="app-logo" aria-hidden="true">${iconHtmlFor(app)}</div>
          <div class="app-text">
            <div class="app-name" id="name-${id}"></div>
            <div class="app-sub" id="cat-${id}"></div>
          </div>
        </div>
        <div class="cell-info" id="info-${id}"></div>
        <div>
          <div id="chip-${id}" class="chip active">
            <span class="chip-dot"></span>
            <span id="chip-txt-${id}"></span>
          </div>
        </div>
        <div class="cell-actions">
          <div id="quick-${id}"></div>
          <span class="chevron" aria-hidden="true">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <path d="m6 9 6 6 6-6"></path>
            </svg>
          </span>
        </div>
      </div>

      <div class="row-drawer" id="drawer-${id}">
        <div class="drawer-desc-row">
          <p class="drawer-desc" id="desc-${id}"></p>
          <span class="pkg-id" id="pkg-${id}"></span>
        </div>

        <div class="telemetry-strip">
          <div class="telemetry-cell">
            <span class="telemetry-label" data-role="lbl-ver"></span>
            <span class="telemetry-value" id="tel-ver-${id}">—</span>
          </div>
          <div class="telemetry-cell">
            <span class="telemetry-label" data-role="lbl-method"></span>
            <span class="telemetry-value" id="tel-method-${id}">—</span>
          </div>
          <div class="telemetry-cell">
            <span class="telemetry-label" data-role="lbl-dir"></span>
            <span class="telemetry-value mono" id="tel-dir-${id}">—</span>
          </div>
        </div>

        <div id="err-${id}" class="error-banner" style="display:none;"></div>

        <div class="drawer-dir-row">
          <label class="drawer-dir-label" for="dir-${id}" data-role="lbl-dirinput"></label>
          <input id="dir-${id}" class="text-input" type="text" spellcheck="false" />
          <span id="msix-note-${id}" class="msix-note" style="display:none;"></span>
          <button id="browse-${id}" class="btn btn-outline btn-sm" type="button" data-role="btn-browse"></button>
          <button id="default-${id}" class="btn btn-outline btn-sm" type="button" data-role="btn-default"></button>
        </div>
        <div class="drawer-actions-row">
          <button id="pinbtn-${id}" class="btn btn-outline btn-sm btn-pin-drawer" type="button" data-role="btn-pin"></button>
          <button id="openfolder-${id}" class="btn btn-outline btn-sm" type="button" data-role="btn-openfolder" style="display:none;"></button>
          <button id="reinstall-${id}" class="btn btn-outline btn-sm" type="button" data-role="btn-reinstall" style="display:none;"></button>
          <span class="drawer-actions-spacer"></span>
          <button id="uninstall-${id}" class="btn btn-danger-outline btn-sm" type="button" data-role="btn-uninstall" style="display:none;"></button>
        </div>
        ${id === 'terminal' ? `
        <div class="drawer-git-section" id="term-cfg-section">
          <div class="drawer-git-head">
            <span class="drawer-git-title" id="term-sec-title"></span>
            <span class="drawer-git-hint" id="term-cfg-hint"></span>
          </div>
          <div class="term-badges" id="term-badges">
            <span class="term-badge" id="term-b-pwsh"></span>
            <span class="term-badge" id="term-b-starship"></span>
            <span class="term-badge" id="term-b-font"></span>
            <span class="term-badge" id="term-b-dir"></span>
          </div>
          <div class="drawer-git-row">
            <label class="drawer-dir-label" for="term-dir" id="term-dir-lbl"></label>
            <input id="term-dir" class="text-input" type="text" spellcheck="false" />
            <button id="btn-term-browse" class="btn btn-outline btn-sm" type="button"></button>
          </div>
          <div class="drawer-git-row term-typo-row">
            <div class="term-typo-field">
              <label class="drawer-dir-label" for="term-font-size" id="term-size-lbl"></label>
              <input id="term-font-size" class="text-input term-num-input" type="number" min="6" max="48" step="1" />
            </div>
            <div class="term-typo-field">
              <label class="drawer-dir-label" for="term-line-height" id="term-lh-lbl"></label>
              <input id="term-line-height" class="text-input term-num-input" type="number" min="0.8" max="3.0" step="0.05" />
            </div>
            <span class="term-typo-spacer"></span>
            <button id="btn-term-apply" class="btn btn-cobalt btn-sm" type="button"></button>
          </div>
          <div id="term-cfg-err" class="git-cfg-err" style="display:none;"></div>
        </div>` : ''}
        ${id === 'git' ? `
        <div class="drawer-git-section" id="git-cfg-section">
          <div class="drawer-git-head">
            <span class="drawer-git-title" id="git-sec-title"></span>
            <span class="drawer-git-hint" id="git-cfg-hint"></span>
          </div>
          <div class="drawer-git-row">
            <div class="git-input-wrap">
              <label class="drawer-dir-label" for="git-name">user.name</label>
              <input id="git-name" class="text-input" type="text" spellcheck="false" />
            </div>
            <div class="git-input-wrap">
              <label class="drawer-dir-label" for="git-email">user.email</label>
              <input id="git-email" class="text-input" type="email" spellcheck="false" />
            </div>
            <button id="btn-git-save" class="btn btn-cobalt btn-sm" type="button" style="display:none;"></button>
          </div>
          <div id="git-cfg-err" class="git-cfg-err" style="display:none;"></div>
        </div>` : ''}
      </div>
    `;

    document.getElementById('rows-scroll').appendChild(item);

    document.getElementById('sum-' + id).addEventListener('click', () => {
      if (expandedIds.has(id)) expandedIds.delete(id);
      else expandedIds.add(id);
      item.classList.toggle('expanded', expandedIds.has(id));
    });

    document.getElementById('chk-wrap-' + id).addEventListener('click', (e) => e.stopPropagation());
    document.getElementById('quick-' + id).addEventListener('click', (e) => e.stopPropagation());

    const chkEl = document.getElementById('chk-' + id);
    chkEl.addEventListener('change', () => {
      if (chkEl.checked) selectedIds.add(id);
      else selectedIds.delete(id);
      syncSelectionControls();
    });

    const dirEl = document.getElementById('dir-' + id);
    dirEl.addEventListener('focus', () => focusedInputs.add(id));
    dirEl.addEventListener('input', () => userEditedInputs.add(id));
    dirEl.addEventListener('blur', () => {
      focusedInputs.delete(id);
      renderAll();
    });

    document.getElementById('browse-' + id).addEventListener('click', () => {
      send({ cmd: 'browse_dir', app_id: id });
    });
    document.getElementById('default-' + id).addEventListener('click', () => {
      const curApp = (latestState.apps || []).find((a) => a.app_id === id);
      dirEl.value = (curApp && curApp.default_dir) || '';
      userEditedInputs.delete(id);
      send({ cmd: 'reset_dir', app_id: id });
      renderAll();
    });
    document.getElementById('pinbtn-' + id).addEventListener('click', () => {
      send({ cmd: 'toggle_pin', app_id: id });
    });
    document.getElementById('openfolder-' + id).addEventListener('click', () => {
      send({ cmd: 'open_dir', app_id: id });
    });
    document.getElementById('reinstall-' + id).addEventListener('click', () => {
      const payload = { cmd: 'install', app_id: id, custom_dir: dirEl.value, user_edited: userEditedInputs.has(id) };
      if (id === 'git') Object.assign(payload, gatherGitFields());
      if (id === 'terminal' || id === 'powershell' || id === 'starship') Object.assign(payload, gatherTerminalFields());
      requestAppInstall(payload);
    });
    document.getElementById('uninstall-' + id).addEventListener('click', () => {
      openUninstallModal([id]);
    });

    if (id === 'terminal') {
      const termDirEl = document.getElementById('term-dir');
      const termSizeEl = document.getElementById('term-font-size');
      const termLhEl = document.getElementById('term-line-height');
      const submitTermDraft = () => {
        send({
          cmd: 'set_terminal_draft',
          starting_dir: termDirEl.value,
          font_size: termSizeEl.value,
          line_height: termLhEl.value,
        });
      };
      const submitTermApply = () => {
        send({
          cmd: 'apply_terminal_setup',
          starting_dir: termDirEl.value,
          font_size: termSizeEl.value,
          line_height: termLhEl.value,
        });
      };
      [
        ['dir', termDirEl],
        ['size', termSizeEl],
        ['lh', termLhEl],
      ].forEach(([key, el]) => {
        el.addEventListener('focus', () => focusedTermInputs.add(key));
        el.addEventListener('input', () => {
          userEditedTermInputs.add(key);
          renderAll();
        });
        el.addEventListener('blur', () => {
          focusedTermInputs.delete(key);
          submitTermDraft();
          renderAll();
        });
        el.addEventListener('keydown', (e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            submitTermApply();
          }
        });
      });
      document.getElementById('btn-term-browse').addEventListener('click', () => {
        send({ cmd: 'browse_terminal_dir' });
      });
      document.getElementById('btn-term-apply').addEventListener('click', submitTermApply);
    }

    if (id === 'git') {
      const gitNameEl = document.getElementById('git-name');
      const gitEmailEl = document.getElementById('git-email');
      const gitSaveBtn = document.getElementById('btn-git-save');

      const submitGitDraft = () => {
        send({ cmd: 'set_git_draft', user_name: gitNameEl.value, user_email: gitEmailEl.value });
      };
      const submitGitSave = () => {
        send({ cmd: 'save_git_config', user_name: gitNameEl.value, user_email: gitEmailEl.value });
      };

      [
        ['name', gitNameEl],
        ['email', gitEmailEl],
      ].forEach(([key, el]) => {
        el.addEventListener('focus', () => focusedGitInputs.add(key));
        el.addEventListener('input', () => {
          userEditedGitInputs.add(key);
          renderAll();
        });
        el.addEventListener('blur', () => {
          focusedGitInputs.delete(key);
          submitGitDraft();
          renderAll();
        });
        el.addEventListener('keydown', (e) => {
          if (e.key === 'Enter') {
            const gitApp = (latestState.apps || []).find((a) => a.app_id === 'git');
            if (gitApp && gitApp.status_kind === 'installed') {
              e.preventDefault();
              submitGitSave();
            }
          }
        });
      });

      gitSaveBtn.addEventListener('click', submitGitSave);
    }

    return item;
  }

  function localized(app, field) {
    return curLang === 'en' ? (app[field + '_en'] || app[field]) : app[field];
  }

  function matchesFilterAndSearch(app) {
    if (activeFilter === 'missing' && isInstalledTabGroup(app.status_kind)) return false;
    if (activeFilter === 'installed' && !isInstalledTabGroup(app.status_kind)) return false;
    if (searchQuery) {
      const hay = (app.name + ' ' + app.winget_id + ' ' + app.category + ' ' + (app.category_en || '')).toLowerCase();
      if (!hay.includes(searchQuery)) return false;
    }
    return true;
  }

  function visibleApps() {
    return (latestState.apps || []).filter(matchesFilterAndSearch);
  }

  function syncSelectionControls() {
    const vis = visibleApps();
    const selectableVis = vis.filter((a) => !isLockedStatus(a.status_kind));
    const chkAll = document.getElementById('chk-all');
    if (selectableVis.length === 0) {
      chkAll.checked = false;
      chkAll.indeterminate = false;
    } else {
      const checkedInVis = selectableVis.filter((a) => selectedIds.has(a.app_id)).length;
      chkAll.checked = checkedInVis === selectableVis.length;
      chkAll.indeterminate = checkedInVis > 0 && checkedInVis < selectableVis.length;
    }

    const validSelected = (latestState.apps || []).filter(
      (a) => selectedIds.has(a.app_id) && !isLockedStatus(a.status_kind)
    );
    const batchBtn = document.getElementById('btn-batch-install');
    batchBtn.disabled = validSelected.length === 0;
    batchBtn.querySelector('span').textContent = T('batch', { n: validSelected.length });

    const isPinnedView = activeView === 'pinned';
    const queuedCount = (latestState.apps || []).filter(
      (a) => a.status_kind === 'queued' || a.status_kind === 'queued_uninstall'
    ).length;
    const cancelQueueBtn = document.getElementById('btn-cancel-queue');
    if (cancelQueueBtn) {
      cancelQueueBtn.style.display = (!isPinnedView && queuedCount > 0) ? 'inline-flex' : 'none';
      cancelQueueBtn.querySelector('span').textContent = T('cancelQueueAll', { n: queuedCount });
    }
    const selectedInstalled = (latestState.apps || []).filter(
      (a) => selectedIds.has(a.app_id) && a.status_kind === 'installed'
    );
    const batchUninstBtn = document.getElementById('btn-batch-uninstall');
    batchUninstBtn.style.display = (!isPinnedView && selectedInstalled.length > 0) ? 'inline-flex' : 'none';
    batchUninstBtn.querySelector('span').textContent = T('batchUninstall', { n: selectedInstalled.length });
  }

  function gatherGitFields() {
    const nameEl = document.getElementById('git-name');
    const emailEl = document.getElementById('git-email');
    return {
      git_user_name: nameEl ? nameEl.value : (latestState.git_draft_name || ''),
      git_user_email: emailEl ? emailEl.value : (latestState.git_draft_email || ''),
    };
  }

  function gatherTerminalFields() {
    const dirEl = document.getElementById('term-dir');
    const sizeEl = document.getElementById('term-font-size');
    const lhEl = document.getElementById('term-line-height');
    return {
      terminal_starting_dir: dirEl ? dirEl.value : (latestState.terminal_draft_dir || '%USERPROFILE%\\dev'),
      terminal_font_size: sizeEl ? sizeEl.value : (latestState.terminal_draft_font_size || String(latestState.terminal_font_size || 12)),
      terminal_line_height: lhEl ? lhEl.value : (latestState.terminal_draft_line_height || latestState.terminal_line_height || '1.25'),
    };
  }

  function gatherCustomDirs() {
    const map = {};
    (latestState.apps || []).forEach((a) => {
      if (userEditedInputs.has(a.app_id)) {
        const el = document.getElementById('dir-' + a.app_id);
        if (el) map[a.app_id] = el.value;
      }
    });
    return map;
  }

  function computeSiblingDir(rawPath) {
    const clean = String(rawPath || '').trim().replace(/^"+|"+$/g, '').replace(/[\\/]+$/, '');
    if (!clean) return 'C:\\Installers';
    if (clean.toLowerCase().endsWith('\\laptop setup') || clean.toLowerCase().endsWith('/laptop setup')) {
      const idx = Math.max(clean.lastIndexOf('\\'), clean.lastIndexOf('/'));
      return idx > 2 ? clean.slice(0, idx) : clean.slice(0, idx + 1);
    }
    return clean;
  }

  function updateWizardSiblingHint() {
    const inp = document.getElementById('wiz-dir-input');
    const hint = document.getElementById('wiz-sibling-hint');
    if (inp && hint) {
      hint.textContent = T('wizSiblingHint', { dir: computeSiblingDir(inp.value) });
    }
  }

  function renderAll() {
    const s = latestState;
    if (s.app_version) {
      document.getElementById('app-ver-tag').textContent = 'v' + s.app_version;
      document.getElementById('settings-ver').textContent = 'v' + s.app_version;
      const wv = document.getElementById('wiz-ver');
      if (wv) wv.textContent = 'v' + s.app_version;
    }

    if (s.setup_mode || document.documentElement.dataset.mode === 'wizard') {
      const wizInp = document.getElementById('wiz-dir-input');
      if (wizInp && !focusedWizDir && !userEditedWizDir && s.wizard_dir) {
        wizInp.value = s.wizard_dir;
      }
      updateWizardSiblingHint();
      const wizBusy = !!s.wizard_installing;
      const wizInstalled = !!s.wizard_installed;
      document.getElementById('wiz-title').textContent = wizInstalled ? T('wizManageTitle') : T('wizTitle');
      document.getElementById('wiz-sub').textContent = wizInstalled ? T('wizManageSub') : T('wizSub');

      const instCard = document.getElementById('wiz-installed-card');
      instCard.style.display = wizInstalled ? 'flex' : 'none';
      if (wizInstalled) {
        document.getElementById('wiz-installed-title').textContent = T('wizInstalledBadge', {
          ver: 'v' + (s.wizard_installed_version || s.app_version || '')
        });
        document.getElementById('wiz-installed-path').textContent = s.wizard_installed_dir || '';
      }
      document.getElementById('btn-wiz-open').disabled = wizBusy;
      document.getElementById('wiz-ok-banner').style.display = s.wizard_uninstalled_notice ? 'block' : 'none';

      if (wizInp) wizInp.disabled = wizBusy;
      document.getElementById('btn-wiz-browse').disabled = wizBusy;
      document.getElementById('wiz-chk-desktop').disabled = wizBusy;
      document.getElementById('wiz-chk-startmenu').disabled = wizBusy;
      document.getElementById('wiz-chk-autostart').disabled = wizBusy;

      const uninstBtn = document.getElementById('btn-wiz-uninstall');
      uninstBtn.style.display = wizInstalled ? 'inline-flex' : 'none';
      uninstBtn.disabled = wizBusy;

      const cancelBtn = document.getElementById('btn-wiz-cancel');
      cancelBtn.disabled = wizBusy;
      cancelBtn.textContent = (wizInstalled || s.wizard_uninstalled_notice) ? T('wizClose') : T('wizCancel');

      const wizInstBtn = document.getElementById('btn-wiz-install');
      wizInstBtn.disabled = wizBusy;
      document.getElementById('lbl-wiz-install').textContent = wizBusy
        ? T('wizWorkingBtn')
        : (wizInstalled ? T('wizReinstallBtn') : T('wizInstallBtn'));

      const wizErr = document.getElementById('wiz-err');
      if (s.wizard_error) {
        wizErr.style.display = 'block';
        wizErr.textContent = s.wizard_error;
      } else {
        wizErr.style.display = 'none';
      }

      const wizProg = document.getElementById('wiz-prog-wrap');
      if (wizBusy) {
        wizProg.style.display = 'flex';
        document.getElementById('wiz-prog-step').textContent = s.wizard_step || T('wizInstallingBtn');
        const pct = Math.min(100, Math.max(0, Math.round(s.wizard_percent || 0)));
        document.getElementById('wiz-prog-pct').textContent = pct + '%';
        document.getElementById('wiz-prog-fill').style.width = pct + '%';
      } else {
        wizProg.style.display = 'none';
      }
      return;
    }

    if (s.base_dir) {
      const baseEl = document.getElementById('settings-base-dir');
      baseEl.textContent = s.base_dir;
    }
    const minTrayEl = document.getElementById('chk-min-tray');
    if (minTrayEl) minTrayEl.checked = s.minimize_to_tray !== false;
    const autoStartEl = document.getElementById('chk-auto-start');
    if (autoStartEl) autoStartEl.checked = !!s.auto_start;
    const overlayChkEl = document.getElementById('chk-desktop-overlay');
    if (overlayChkEl) overlayChkEl.checked = s.overlay_enabled !== false;
    const desktopIconsChkEl = document.getElementById('chk-create-desktop-icons');
    if (desktopIconsChkEl) desktopIconsChkEl.checked = !!s.create_desktop_shortcuts;

    const upBtn = document.getElementById('btn-self-update');
    if (s.update_available) {
      upBtn.style.display = 'inline-flex';
      upBtn.disabled = !!s.update_in_progress;
      upBtn.querySelector('.update-label').textContent = s.update_in_progress
        ? T('updating')
        : (s.update_error ? T('updateFailed') : T('updateBtn', { remote: s.update_remote_version || '' }));
      upBtn.title = s.update_error || '';
    } else {
      upBtn.style.display = 'none';
    }

    const wgChip = document.getElementById('winget-chip');
    const wgText = document.getElementById('winget-text');
    const wgInstallBtn = document.getElementById('btn-install-winget');
    if (!s.winget_checked) {
      wgChip.className = 'chip';
      wgText.textContent = T('wingetChecking');
      if (wgInstallBtn) wgInstallBtn.style.display = 'none';
    } else if (s.winget_version) {
      wgChip.className = 'chip ready';
      wgText.textContent = 'Winget ' + s.winget_version;
      if (wgInstallBtn) wgInstallBtn.style.display = 'none';
    } else {
      wgChip.className = 'chip warn';
      wgText.textContent = T('wingetDirect');
      if (wgInstallBtn) wgInstallBtn.style.display = 'inline-flex';
    }

    const savedSeq = s.git_config_saved_seq || 0;
    if (savedSeq > lastGitSavedSeq) {
      lastGitSavedSeq = savedSeq;
      userEditedGitInputs.clear();
      gitSavedFlashUntil = performance.now() + 2600;
      setTimeout(() => renderAll(), 2650);
    }
    if (s.git_config_error) {
      expandedIds.add('git');
    }

    const termSavedSeq = s.terminal_saved_seq || 0;
    if (termSavedSeq > lastTermSavedSeq) {
      lastTermSavedSeq = termSavedSeq;
      userEditedTermInputs.clear();
      termSavedFlashUntil = performance.now() + 2600;
      setTimeout(() => renderAll(), 2650);
    }
    if (s.terminal_error) {
      expandedIds.add('terminal');
    }

    const apps = s.apps || [];
    updateSplash(apps);
    let installedCount = 0;
    let missingCount = 0;
    let anyScanning = false;

    for (const a of apps) {
      if (isInstalledTabGroup(a.status_kind)) installedCount++;
      else if (a.status_kind !== 'checking') missingCount++;
      if (a.status_kind === 'checking') anyScanning = true;

      const prevStatus = prevStatusById.get(a.app_id);
      if (!autoCheckDecided.has(a.app_id) && a.status_kind !== 'checking') {
        autoCheckDecided.add(a.app_id);
        if (a.status_kind === 'not_installed') selectedIds.add(a.app_id);
      } else if (prevStatus && prevStatus !== a.status_kind) {
        if (prevStatus === 'installed' && a.status_kind === 'not_installed') {
          selectedIds.add(a.app_id);
        } else if (prevStatus !== 'installed' && a.status_kind === 'installed') {
          selectedIds.delete(a.app_id);
        }
      }
      if (a.status_kind !== 'checking') {
        prevStatusById.set(a.app_id, a.status_kind);
      }
      const prevErr = prevErrorById.get(a.app_id) || '';
      const curErr = a.error_text || '';
      if (curErr && curErr !== prevErr) expandedIds.add(a.app_id);
      prevErrorById.set(a.app_id, curErr);
      if (a.status_kind === 'failed') expandedIds.add(a.app_id);
    }

    document.getElementById('tab-all').textContent = T('tabAll', { n: apps.length });
    document.getElementById('tab-missing').textContent = T('tabMissing', { n: missingCount });
    document.getElementById('tab-installed').textContent = T('tabInstalled', { n: installedCount });
    document.getElementById('btn-refresh').disabled = anyScanning;

    let visibleCount = 0;
    const pinnedOrder = Array.isArray(s.pinned_apps) ? s.pinned_apps : [];
    const validPinned = pinnedOrder
      .map((pid) => apps.find((x) => x.app_id === pid))
      .filter(Boolean);

    const isPinnedView = activeView === 'pinned';
    document.getElementById('view-lbl-setup').textContent = T('viewSetup');
    document.getElementById('view-lbl-pinned').textContent = T('viewPinned');
    document.getElementById('view-tab-setup').classList.toggle('active', !isPinnedView);
    document.getElementById('view-tab-pinned').classList.toggle('active', isPinnedView);

    document.getElementById('setup-search-wrap').style.display = isPinnedView ? 'none' : '';
    document.getElementById('setup-filter-tabs').style.display = isPinnedView ? 'none' : '';
    document.getElementById('btn-batch-install').style.display = isPinnedView ? 'none' : '';
    document.getElementById('setup-panel').style.display = isPinnedView ? 'none' : '';
    document.getElementById('pinned-panel').style.display = isPinnedView ? 'flex' : 'none';

    const overlayBtn = document.getElementById('btn-toggle-overlay');
    if (overlayBtn) {
      const ovOn = s.overlay_enabled !== false;
      overlayBtn.style.display = isPinnedView ? 'inline-flex' : 'none';
      overlayBtn.className = 'btn ' + (ovOn ? 'btn-cobalt' : 'btn-outline');
      const ovLbl = document.getElementById('lbl-toggle-overlay');
      if (ovLbl) ovLbl.textContent = ovOn ? T('overlayBtnOn') : T('overlayBtnOff');
    }
    const managePinsBtn = document.getElementById('btn-manage-pins');
    managePinsBtn.style.display = (isPinnedView && validPinned.length > 0) ? 'inline-flex' : 'none';
    document.getElementById('lbl-manage-pins').textContent = pinPickerOpen ? T('doneManagePins') : T('managePins');

    const pinnedEmpty = document.getElementById('pinned-empty');
    pinnedEmpty.style.display = validPinned.length === 0 ? 'block' : 'none';
    document.getElementById('pinned-empty-title').textContent = T('pinEmptyTitle');
    document.getElementById('pinned-empty-sub').textContent = T('pinEmptySub');

    const pinnedGrid = document.getElementById('pinned-grid');
    pinnedGrid.style.display = validPinned.length > 0 ? 'grid' : 'none';
    const pinnedGridSig = validPinned
      .map((pa) => `${pa.app_id}:${pa.status_kind}:${pa.version || ''}`)
      .join('|') + ':' + curLang;
    if (pinnedGrid.dataset.sig !== pinnedGridSig) {
      pinnedGrid.dataset.sig = pinnedGridSig;
      pinnedGrid.innerHTML = '';
      for (const pa of validPinned) {
        const isReady = pa.status_kind === 'installed';
        const card = document.createElement('div');
        card.className = 'pin-card' + (isReady ? '' : ' is-missing');
        card.setAttribute('role', 'button');
        card.setAttribute('tabindex', '0');

        const footHtml = isReady
          ? `<span class="ver-tag">${escapeHtml(versionLabel(pa.version || ''))}</span>
             <span class="pin-card-open">${escapeHtml(T('openApp'))} <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 17 17 7"></path><path d="M7 7h10v10"></path></svg></span>`
          : `<span class="pin-card-missing">${escapeHtml(T('pinCardNotInstalled'))}</span>`;

        card.innerHTML = `
          <div class="pin-card-top">
            <div class="pin-card-logo" aria-hidden="true">${iconHtmlFor(pa)}</div>
            <button type="button" class="pin-card-remove" aria-label="${escapeHtml(T('unpinApp'))}">×</button>
          </div>
          <div class="pin-card-body">
            <div class="pin-card-name">${escapeHtml(pa.name)}</div>
            <div class="pin-card-cat">${escapeHtml(localized(pa, 'category'))}</div>
          </div>
          <div class="pin-card-foot">${footHtml}</div>
        `;

        const activateCard = () => {
          if (isReady) {
            send({ cmd: 'launch_app', app_id: pa.app_id });
          } else {
            activeView = 'setup';
            expandedIds.add(pa.app_id);
            renderAll();
            const rowTarget = document.getElementById('row-' + pa.app_id);
            if (rowTarget) rowTarget.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
          }
        };

        card.addEventListener('click', activateCard);
        card.addEventListener('keydown', (e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            activateCard();
          }
        });

        card.querySelector('.pin-card-remove').addEventListener('click', (e) => {
          e.stopPropagation();
          send({ cmd: 'toggle_pin', app_id: pa.app_id });
        });

        pinnedGrid.appendChild(card);
      }
    }

    const showPicker = validPinned.length === 0 || pinPickerOpen;
    const pinPicker = document.getElementById('pin-picker');
    pinPicker.style.display = showPicker ? 'flex' : 'none';
    pinPicker.classList.toggle('no-divider', validPinned.length === 0);
    document.getElementById('pin-picker-title').textContent = T('pinPickerTitle');

    const pickerGrid = document.getElementById('pin-picker-grid');
    const pickerSig = apps.map((a) => `${a.app_id}:${a.pinned ? '1' : '0'}:${a.status_kind}`).join('|') + ':' + curLang;
    if (pickerGrid.dataset.sig !== pickerSig) {
      pickerGrid.dataset.sig = pickerSig;
      pickerGrid.innerHTML = '';
      for (const a of apps) {
        const itemBtn = document.createElement('button');
        itemBtn.type = 'button';
        itemBtn.className = 'pin-pick-item' + (a.pinned ? ' is-pinned' : '');
        itemBtn.innerHTML = `${iconHtmlFor(a)}<span>${escapeHtml(a.name)}</span><span class="pin-pick-mark">${a.pinned ? '✓' : '+'}</span>`;
        itemBtn.addEventListener('click', () => send({ cmd: 'toggle_pin', app_id: a.app_id }));
        pickerGrid.appendChild(itemBtn);
      }
    }

    const rowsScroll = document.getElementById('rows-scroll');
    const orderSig = apps.map((a) => a.app_id).join(',');
    const orderChanged = rowsScroll.dataset.orderSig !== orderSig;
    if (orderChanged) rowsScroll.dataset.orderSig = orderSig;

    for (const a of apps) {
      const id = a.app_id;
      const rowEl = ensureRowDom(a);
      if (orderChanged) rowsScroll.appendChild(rowEl);
      const show = matchesFilterAndSearch(a);
      rowEl.style.display = show ? 'block' : 'none';
      if (show) visibleCount++;
      rowEl.classList.toggle('expanded', expandedIds.has(id));

      const dirEl = document.getElementById('dir-' + id);
      if (!focusedInputs.has(id) && !userEditedInputs.has(id)) {
        dirEl.value = a.custom_dir || '';
      }

      const isBusy = isBusyStatus(a.status_kind);
      const isLocked = isLockedStatus(a.status_kind);
      const pctVal = typeof a.percent === 'number' ? Math.min(100, Math.max(0, Math.round(a.percent))) : null;
      const effectiveDir = dirEl.value.trim();

      const chkEl = document.getElementById('chk-' + id);
      chkEl.disabled = isLocked;
      chkEl.checked = selectedIds.has(id);

      const hideDirPicker = a.is_msix || a.custom_dir_supported === false;
      dirEl.disabled = isLocked;
      dirEl.style.display = hideDirPicker ? 'none' : '';
      rowEl.querySelector('[data-role="lbl-dirinput"]').style.display = hideDirPicker ? 'none' : '';
      const msixNoteEl = document.getElementById('msix-note-' + id);
      msixNoteEl.style.display = hideDirPicker ? '' : 'none';
      msixNoteEl.textContent = a.is_msix ? T('msixNote') : T('fixedDirNote');
      document.getElementById('browse-' + id).style.display = hideDirPicker ? 'none' : '';
      document.getElementById('default-' + id).style.display = hideDirPicker ? 'none' : '';
      document.getElementById('browse-' + id).disabled = isLocked;
      document.getElementById('default-' + id).disabled = isLocked;
      document.getElementById('openfolder-' + id).style.display = a.status_kind === 'installed' ? 'inline-flex' : 'none';
      const reinstallBtnEl = document.getElementById('reinstall-' + id);
      reinstallBtnEl.style.display = a.status_kind === 'installed' ? 'inline-flex' : 'none';
      reinstallBtnEl.className = 'btn btn-sm ' + (a.available_version ? 'btn-cobalt' : 'btn-outline');
      const uninstDrawerBtn = document.getElementById('uninstall-' + id);
      uninstDrawerBtn.style.display = a.status_kind === 'installed' ? 'inline-flex' : 'none';
      uninstDrawerBtn.disabled = isLocked;
      if (uninstDrawerBtn.dataset.lang !== curLang) {
        uninstDrawerBtn.dataset.lang = curLang;
        uninstDrawerBtn.innerHTML = `${TRASH_SVG}<span>${escapeHtml(T('uninstall'))}</span>`;
      }
      const pinBtnEl = document.getElementById('pinbtn-' + id);
      const pinDrawerSig = (a.pinned ? '1' : '0') + ':' + curLang;
      if (pinBtnEl.dataset.sig !== pinDrawerSig) {
        pinBtnEl.dataset.sig = pinDrawerSig;
        pinBtnEl.className = 'btn btn-outline btn-sm btn-pin-drawer' + (a.pinned ? ' is-pinned' : '');
        pinBtnEl.innerHTML = `<svg width="12" height="12" viewBox="0 0 24 24" fill="${a.pinned ? 'currentColor' : 'none'}" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"></path><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"></path></svg><span>${escapeHtml(a.pinned ? T('unpinApp') : T('pinApp'))}</span>`;
      }

      let gitSigPart = '';
      if (id === 'git') {
        const gitNameEl = document.getElementById('git-name');
        const gitEmailEl = document.getElementById('git-email');
        if (!focusedGitInputs.has('name') && !userEditedGitInputs.has('name')) {
          gitNameEl.value = s.git_user_name != null ? s.git_user_name : (s.git_draft_name || '');
        }
        if (!focusedGitInputs.has('email') && !userEditedGitInputs.has('email')) {
          gitEmailEl.value = s.git_user_email != null ? s.git_user_email : (s.git_draft_email || '');
        }
        const gitLocked = isLocked || !!s.git_config_saving;
        gitNameEl.disabled = gitLocked;
        gitEmailEl.disabled = gitLocked;

        const curName = gitNameEl.value.trim();
        const curEmail = gitEmailEl.value.trim();
        const liveName = (s.git_user_name || '').trim();
        const liveEmail = (s.git_user_email || '').trim();
        const gitDirty = curName !== liveName || curEmail !== liveEmail;
        const flashActive = performance.now() < gitSavedFlashUntil;

        const gitSaveBtn = document.getElementById('btn-git-save');
        gitSaveBtn.style.display = a.status_kind === 'installed' ? 'inline-flex' : 'none';
        gitSaveBtn.className = 'btn btn-sm ' + (gitDirty || (!liveName && !liveEmail) ? 'btn-cobalt' : 'btn-outline');
        gitSaveBtn.disabled = gitLocked || (!gitDirty && (!!liveName || !!liveEmail)) || (!curName && !curEmail);
        gitSaveBtn.textContent = s.git_config_saving ? T('gitSavingBtn') : T('gitSaveBtn');

        document.getElementById('git-sec-title').textContent = T('gitSecTitle');
        gitNameEl.placeholder = T('gitNamePh');
        gitEmailEl.placeholder = T('gitEmailPh');

        const hintEl = document.getElementById('git-cfg-hint');
        if (a.status_kind === 'installed') {
          if (flashActive) {
            hintEl.className = 'drawer-git-hint saved';
            hintEl.textContent = T('gitSavedBadge');
          } else if (gitDirty) {
            hintEl.className = 'drawer-git-hint warn';
            hintEl.textContent = T('gitUnsaved');
          } else if (liveName || liveEmail) {
            hintEl.className = 'drawer-git-hint ok';
            hintEl.textContent = T('gitConfigured');
          } else {
            hintEl.className = 'drawer-git-hint warn';
            hintEl.textContent = T('gitMissingHint');
          }
        } else {
          hintEl.className = 'drawer-git-hint';
          hintEl.textContent = T('gitAutoApplyHint');
        }

        const gitErrEl = document.getElementById('git-cfg-err');
        if (s.git_config_error) {
          gitErrEl.style.display = 'block';
          gitErrEl.textContent = s.git_config_error;
        } else {
          gitErrEl.style.display = 'none';
        }

        gitSigPart = [
          liveName,
          liveEmail,
          curName,
          curEmail,
          s.git_config_saving ? '1' : '0',
          s.git_config_error || '',
          flashActive ? '1' : '0',
        ].join('\u0002');
      }

      let termSigPart = '';
      if (id === 'terminal') {
        const termDirEl = document.getElementById('term-dir');
        const termSizeEl = document.getElementById('term-font-size');
        const termLhEl = document.getElementById('term-line-height');
        if (!focusedTermInputs.has('dir') && !userEditedTermInputs.has('dir')) {
          termDirEl.value = s.terminal_draft_dir || s.terminal_starting_dir || '%USERPROFILE%\\dev';
        }
        if (!focusedTermInputs.has('size') && !userEditedTermInputs.has('size')) {
          termSizeEl.value = s.terminal_draft_font_size || String(s.terminal_font_size || 12);
        }
        if (!focusedTermInputs.has('lh') && !userEditedTermInputs.has('lh')) {
          termLhEl.value = s.terminal_draft_line_height || s.terminal_line_height || '1.25';
        }
        const termLocked = isLocked || !!s.terminal_saving;
        termDirEl.disabled = termLocked;
        termSizeEl.disabled = termLocked;
        termLhEl.disabled = termLocked;
        document.getElementById('btn-term-browse').disabled = termLocked;
        document.getElementById('btn-term-browse').textContent = T('browse');

        const pwshInstalled = apps.some((x) => x.app_id === 'powershell' && x.status_kind === 'installed');
        const starshipInstalled = apps.some((x) => x.app_id === 'starship' && x.status_kind === 'installed');
        const termReady = pwshInstalled && starshipInstalled
          && !!s.terminal_font_ok && !!s.terminal_starship_ok && !!s.terminal_wt_ok && !!s.terminal_dev_dir_ok;
        const termFlash = performance.now() < termSavedFlashUntil;

        document.getElementById('term-sec-title').textContent = T('termSecTitle');
        document.getElementById('term-dir-lbl').textContent = T('termDirLbl');
        document.getElementById('term-size-lbl').textContent = T('termFontSizeLbl');
        document.getElementById('term-lh-lbl').textContent = T('termLineHeightLbl');
        termDirEl.placeholder = T('termDirPh');

        const setBadge = (elId, ok, label) => {
          const el = document.getElementById(elId);
          el.className = 'term-badge ' + (ok ? 'ok' : 'warn');
          el.innerHTML = (ok ? '<span class="term-badge-chk">✔</span> ' : '○ ') + escapeHtml(label);
        };
        setBadge('term-b-pwsh', pwshInstalled, T('termBadgePwsh'));
        setBadge('term-b-starship', starshipInstalled && !!s.terminal_starship_ok, T('termBadgeStarship'));
        setBadge('term-b-font', !!s.terminal_font_ok && !!s.terminal_wt_ok, T('termBadgeFont'));
        const curTermDir = (termDirEl.value || s.terminal_starting_dir || '%USERPROFILE%\\dev').trim();
        setBadge('term-b-dir', !!s.terminal_dev_dir_ok, T('termBadgeDir', { dir: curTermDir }));

        const tHintEl = document.getElementById('term-cfg-hint');
        if (termFlash) {
          tHintEl.className = 'drawer-git-hint saved';
          tHintEl.textContent = T('termSavedBadge');
        } else if (a.status_kind === 'installed') {
          tHintEl.className = termReady ? 'drawer-git-hint ok' : 'drawer-git-hint warn';
          tHintEl.textContent = termReady ? T('termConfigured') : T('termIncomplete');
        } else {
          tHintEl.className = 'drawer-git-hint';
          tHintEl.textContent = T('termAutoApplyHint');
        }

        const liveTermDir = (s.terminal_starting_dir || '').trim();
        const curSize = (termSizeEl.value || '').trim();
        const liveSize = String(s.terminal_font_size || 12);
        const curLh = (termLhEl.value || '').trim().replace(',', '.');
        const liveLh = String(s.terminal_line_height || '1.25').trim();
        const termDirty = curTermDir.toLowerCase() !== liveTermDir.toLowerCase()
          || curSize !== liveSize
          || curLh !== liveLh;
        const applyBtn = document.getElementById('btn-term-apply');
        applyBtn.className = 'btn btn-sm ' + (!termReady || termDirty ? 'btn-cobalt' : 'btn-outline');
        applyBtn.disabled = termLocked;
        applyBtn.textContent = s.terminal_saving ? T('termApplyingBtn') : T('termApplyBtn');

        const tErrEl = document.getElementById('term-cfg-err');
        if (s.terminal_error) {
          tErrEl.style.display = 'block';
          tErrEl.textContent = s.terminal_error;
        } else {
          tErrEl.style.display = 'none';
        }

        termSigPart = [
          pwshInstalled ? '1' : '0',
          starshipInstalled ? '1' : '0',
          s.terminal_font_ok ? '1' : '0',
          s.terminal_starship_ok ? '1' : '0',
          s.terminal_wt_ok ? '1' : '0',
          s.terminal_dev_dir_ok ? '1' : '0',
          curTermDir,
          curSize,
          curLh,
          s.terminal_saving ? '1' : '0',
          s.terminal_error || '',
          termFlash ? '1' : '0',
        ].join('\u0002');
      }

      const rowSig = [
        curLang,
        a.status_kind,
        a.version || '',
        a.available_version || '',
        a.install_dir || '',
        a.method || '',
        a.step_text || '',
        pctVal === null ? '' : pctVal,
        a.error_text || '',
        effectiveDir,
        gitSigPart,
        termSigPart,
      ].join('\u0001');

      if (rowEl.dataset.rowSig !== rowSig) {
        rowEl.dataset.rowSig = rowSig;

        document.getElementById('name-' + id).textContent = a.name;
        document.getElementById('cat-' + id).textContent = localized(a, 'category');
        document.getElementById('desc-' + id).textContent = localized(a, 'description');
        document.getElementById('pkg-' + id).textContent = a.winget_id || '—';

        rowEl.querySelector('[data-role="lbl-ver"]').textContent = T('telVersion');
        rowEl.querySelector('[data-role="lbl-method"]').textContent = T('telMethod');
        rowEl.querySelector('[data-role="lbl-dir"]').textContent = T('telDir');
        rowEl.querySelector('[data-role="lbl-dirinput"]').textContent = T('dirLabel');
        rowEl.querySelector('[data-role="btn-browse"]').textContent = T('browse');
        rowEl.querySelector('[data-role="btn-default"]').textContent = T('dirDefault');
        rowEl.querySelector('[data-role="btn-openfolder"]').textContent = T('openFolder');
        rowEl.querySelector('[data-role="btn-reinstall"]').textContent = a.available_version
          ? T('updateToVer', { ver: a.available_version })
          : T('reinstall');
        dirEl.placeholder = T('dirPh');

        const chipEl = document.getElementById('chip-' + id);
        const chipTxt = document.getElementById('chip-txt-' + id);
        const infoEl = document.getElementById('info-' + id);
        const telVer = document.getElementById('tel-ver-' + id);
        const telMethod = document.getElementById('tel-method-' + id);
        const telDir = document.getElementById('tel-dir-' + id);
        const errBox = document.getElementById('err-' + id);
        errBox.style.display = 'none';

        if (a.status_kind === 'installed') {
          chipEl.className = 'chip ready';
          chipTxt.textContent = T('chipInstalled');
          let warnNoteHtml = '';
          if (a.error_text) {
            warnNoteHtml = `<span class="info-err-note">• ${escapeHtml(a.error_text)}</span>`;
            errBox.style.display = 'block';
            errBox.textContent = a.error_text;
          } else if (id === 'git') {
            const gn = (s.git_user_name || '').trim();
            const ge = (s.git_user_email || '').trim();
            if (!gn && !ge) {
              warnNoteHtml = `<span class="info-warn-note">• ${escapeHtml(T('gitRowMissing'))}</span>`;
            }
          } else if (id === 'terminal') {
            const pwshOk = apps.some((x) => x.app_id === 'powershell' && x.status_kind === 'installed');
            const starOk = apps.some((x) => x.app_id === 'starship' && x.status_kind === 'installed');
            const termAllOk = pwshOk && starOk && !!s.terminal_font_ok && !!s.terminal_starship_ok && !!s.terminal_wt_ok && !!s.terminal_dev_dir_ok;
            if (!termAllOk) {
              warnNoteHtml = `<span class="info-warn-note">• ${escapeHtml(T('termRowIncomplete'))}</span>`;
            }
          }
          const upgradeHtml = a.available_version
            ? `<span class="upgrade-badge" title="${escapeHtml(T('upgradeBadgeTitle', { ver: a.available_version }))}">${escapeHtml(T('upgradeBadge', { ver: a.available_version }))}</span>`
            : '';
          infoEl.innerHTML = `<div class="info-main">
            <span class="ver-tag">${escapeHtml(versionLabel(a.version || ''))}</span>
            ${upgradeHtml}
            ${warnNoteHtml}
          </div>`;
          telVer.textContent = versionLabel(a.version || '');
          telVer.className = 'telemetry-value';
          telMethod.textContent = methodLabel(a.method);
          telMethod.className = 'telemetry-value';
          telDir.textContent = a.install_dir || '—';
          telDir.className = 'telemetry-value mono';
        } else if (a.status_kind === 'not_installed') {
          chipEl.className = 'chip warn';
          chipTxt.textContent = T('chipMissing');
          infoEl.innerHTML = `<div class="info-main"><span class="path-preview muted">—</span></div>`;
          telVer.textContent = T('none');
          telVer.className = 'telemetry-value muted';
          telMethod.textContent = T('scanned3');
          telMethod.className = 'telemetry-value muted';
          telDir.textContent = T('notFound');
          telDir.className = 'telemetry-value muted';
        } else if (a.status_kind === 'queued') {
          chipEl.className = 'chip queued';
          chipTxt.textContent = T('chipQueued');
          infoEl.innerHTML = `<div class="info-main"><span class="path-preview muted">${escapeHtml(T('queuedInfo'))}</span></div>`;
        } else if (a.status_kind === 'installing') {
          chipEl.className = 'chip active';
          chipTxt.textContent = T('chipInstalling');
          const pctLabel = pctVal !== null ? `${pctVal}%` : '';
          const barHtml = pctVal !== null
            ? `<div class="progress-fill" style="width:${pctVal}%"></div>`
            : `<div class="progress-indeterminate"></div>`;
          infoEl.innerHTML = `
            <div class="inline-prog-meta">
              <span>${escapeHtml(a.step_text || T('installingInfo'))}</span>
              <span>${pctLabel}</span>
            </div>
            <div class="progress-track">${barHtml}</div>`;
        } else if (a.status_kind === 'queued_uninstall') {
          chipEl.className = 'chip queued';
          chipTxt.textContent = T('chipQueuedUninstall');
          infoEl.innerHTML = `<div class="info-main"><span class="path-preview muted">${escapeHtml(T('queuedUninstallInfo'))}</span></div>`;
        } else if (a.status_kind === 'uninstalling') {
          chipEl.className = 'chip danger';
          chipTxt.textContent = T('chipUninstalling');
          infoEl.innerHTML = `
            <div class="inline-prog-meta" style="color:var(--err-fg)">
              <span>${escapeHtml(a.step_text || T('uninstallingInfo'))}</span>
              <span></span>
            </div>
            <div class="progress-track"><div class="progress-indeterminate danger"></div></div>`;
        } else if (a.status_kind === 'failed') {
          chipEl.className = 'chip danger';
          chipTxt.textContent = T('chipFailed');
          infoEl.innerHTML = `<div class="info-main"><span class="path-preview err">${escapeHtml(a.error_text || T('failedInfo'))}</span></div>`;
          errBox.style.display = 'block';
          errBox.textContent = a.error_text || T('errFallback');
        } else {
          chipEl.className = 'chip active';
          chipTxt.textContent = T('chipScanning');
          infoEl.innerHTML = `<div class="info-main"><span class="path-preview muted">${escapeHtml(T('checkingInfo'))}</span></div>`;
        }
      }

      const quickWrap = document.getElementById('quick-' + id);
      const sig = a.status_kind + ':' + curLang;
      if (quickWrap.dataset.sig !== sig) {
        quickWrap.dataset.sig = sig;
        quickWrap.innerHTML = '';

        if (a.status_kind === 'installed') {
          const openBtn = document.createElement('button');
          openBtn.type = 'button';
          openBtn.className = 'btn btn-outline btn-sm';
          openBtn.textContent = T('openApp');
          openBtn.onclick = () => send({ cmd: 'launch_app', app_id: id });
          quickWrap.appendChild(openBtn);

          const uninstBtn = document.createElement('button');
          uninstBtn.type = 'button';
          uninstBtn.className = 'btn btn-danger-outline btn-icon-sm';
          uninstBtn.title = T('uninstall');
          uninstBtn.setAttribute('aria-label', T('uninstall'));
          uninstBtn.innerHTML = TRASH_SVG;
          uninstBtn.onclick = () => openUninstallModal([id]);
          quickWrap.appendChild(uninstBtn);
        } else if (a.status_kind === 'queued' || a.status_kind === 'queued_uninstall') {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'btn btn-outline btn-sm';
          btn.textContent = T('cancelQueuedBtn');
          btn.onclick = () => send({ cmd: 'cancel_queued', app_id: id });
          quickWrap.appendChild(btn);
        } else if (a.status_kind === 'uninstalling') {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'btn btn-danger-outline btn-sm';
          btn.disabled = true;
          btn.textContent = T('uninstallingBtn');
          quickWrap.appendChild(btn);
        } else {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'btn btn-cobalt btn-sm';
          btn.disabled = isBusy;
          btn.textContent = a.status_kind === 'installing' ? T('installingBtn') : T('install');
          btn.onclick = () => {
            const payload = { cmd: 'install', app_id: id, custom_dir: dirEl.value, user_edited: userEditedInputs.has(id) };
            if (id === 'git') Object.assign(payload, gatherGitFields());
            if (id === 'terminal' || id === 'powershell' || id === 'starship') Object.assign(payload, gatherTerminalFields());
            requestAppInstall(payload);
          };
          quickWrap.appendChild(btn);
        }
      }
    }

    let emptyEl = document.getElementById('empty-state');
    if (visibleCount === 0 && apps.length > 0) {
      if (!emptyEl) {
        emptyEl = document.createElement('div');
        emptyEl.id = 'empty-state';
        emptyEl.className = 'empty-state';
        document.getElementById('rows-scroll').appendChild(emptyEl);
      }
      emptyEl.style.display = 'block';
      emptyEl.textContent = T('empty');
    } else if (emptyEl) {
      emptyEl.style.display = 'none';
    }

    syncSelectionControls();

    const logs = Array.isArray(s.logs) ? s.logs : [];
    document.getElementById('log-latest').textContent = logs.length ? logs[logs.length - 1] : T('logStarting');
    const dockOpen = document.getElementById('log-dock').classList.contains('open');
    document.getElementById('btn-toggle-log').textContent =
      `${T('logBtn', { n: logs.length })} ${dockOpen ? '▾' : '▴'}`;

    const logSeq = typeof s.log_seq === 'number' ? s.log_seq : logs.length;
    if (logs.length > 0 && logSeq !== lastLogSeq) {
      lastLogSeq = logSeq;
      const logBody = document.getElementById('log-body');
      logBody.innerHTML = '';
      for (const line of logs) {
        const div = document.createElement('div');
        let cls = 'log-line';
        if (line.startsWith('✔')) cls += ' ok';
        else if (line.startsWith('⚠')) cls += ' warn';
        else if (line.startsWith('✖')) cls += ' err';
        div.className = cls;
        div.textContent = line;
        logBody.appendChild(div);
      }
      logBody.scrollTop = logBody.scrollHeight;
    }
  }

