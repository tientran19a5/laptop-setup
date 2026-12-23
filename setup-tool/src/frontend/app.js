  // ---------------------------------------------------------------- events
  document.getElementById('btn-self-update').addEventListener('click', () => send({ cmd: 'self_update' }));
  document.getElementById('btn-install-winget').addEventListener('click', () => send({ cmd: 'install_winget' }));

  const wizDirEl = document.getElementById('wiz-dir-input');
  wizDirEl.addEventListener('focus', () => { focusedWizDir = true; });
  wizDirEl.addEventListener('input', () => {
    userEditedWizDir = true;
    updateWizardSiblingHint();
  });
  wizDirEl.addEventListener('blur', () => { focusedWizDir = false; });
  document.getElementById('btn-wiz-browse').addEventListener('click', () => {
    send({ cmd: 'wizard_browse', current_dir: wizDirEl.value });
  });
  document.getElementById('btn-wiz-cancel').addEventListener('click', () => {
    send({ cmd: 'wizard_cancel' });
  });
  document.getElementById('btn-wiz-open').addEventListener('click', () => {
    send({ cmd: 'wizard_open_existing' });
  });
  document.getElementById('btn-wiz-uninstall').addEventListener('click', () => {
    send({ cmd: 'wizard_uninstall' });
  });
  document.getElementById('btn-wiz-install').addEventListener('click', () => {
    send({
      cmd: 'wizard_install',
      install_dir: wizDirEl.value,
      desktop_shortcut: document.getElementById('wiz-chk-desktop').checked,
      start_menu_shortcut: document.getElementById('wiz-chk-startmenu').checked,
      auto_start: document.getElementById('wiz-chk-autostart').checked,
    });
  });

  const settingsModal = document.getElementById('settings-modal');
  const setSettingsOpen = (open) => settingsModal.classList.toggle('open', open);
  document.getElementById('btn-settings').addEventListener('click', () => setSettingsOpen(true));
  document.getElementById('btn-settings-close').addEventListener('click', () => setSettingsOpen(false));
  settingsModal.addEventListener('click', (e) => { if (e.target === settingsModal) setSettingsOpen(false); });

  const uninstallModal = document.getElementById('uninstall-modal');
  document.getElementById('btn-uninstall-close').addEventListener('click', closeUninstallModal);
  document.getElementById('btn-uninstall-cancel').addEventListener('click', closeUninstallModal);
  uninstallModal.addEventListener('click', (e) => { if (e.target === uninstallModal) closeUninstallModal(); });
  document.getElementById('btn-uninstall-confirm').addEventListener('click', () => {
    const ids = pendingUninstallIds.slice();
    if (ids.length === 0) return;
    ids.forEach((id) => selectedIds.delete(id));
    closeUninstallModal();
    if (ids.length === 1) {
      send({ cmd: 'uninstall', app_id: ids[0] });
    } else {
      send({ cmd: 'uninstall_batch', app_ids: ids });
    }
    renderAll();
  });

  const installModal = document.getElementById('install-modal');
  document.getElementById('btn-install-close').addEventListener('click', closeInstallModal);
  document.getElementById('btn-install-cancel').addEventListener('click', closeInstallModal);
  installModal.addEventListener('click', (e) => { if (e.target === installModal) closeInstallModal(); });
  document.getElementById('btn-install-confirm').addEventListener('click', () => {
    const apps = latestState.apps || [];
    const targets = pendingInstallTargets.filter((t) =>
      apps.some((a) => a.app_id === t.app_id && !isLockedStatus(a.status_kind))
    );
    closeInstallModal();
    if (targets.length > 0) {
      requestBatchInstall({ cmd: 'install_batch', targets, ...gatherGitFields(), ...gatherTerminalFields() });
    }
  });

  const nodeVersionModal = document.getElementById('node-version-modal');
  document.getElementById('btn-node-version-close').addEventListener('click', closeNodeVersionModal);
  document.getElementById('btn-node-version-cancel').addEventListener('click', closeNodeVersionModal);
  document.getElementById('btn-node-version-install').addEventListener('click', confirmNodeVersionInstall);
  document.getElementById('node-version-input').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') confirmNodeVersionInstall();
  });
  nodeVersionModal.addEventListener('click', (e) => {
    if (e.target === nodeVersionModal) closeNodeVersionModal();
  });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      setSettingsOpen(false);
      closeUninstallModal();
      closeInstallModal();
      closeNodeVersionModal();
    }
  });

  document.getElementById('btn-refresh').addEventListener('click', () => {
    send({ cmd: 'refresh_all', custom_dirs: gatherCustomDirs() });
  });

  document.getElementById('btn-root-dir').addEventListener('click', () => send({ cmd: 'browse_root_dir' }));
  document.getElementById('chk-min-tray').addEventListener('change', (e) => {
    send({ cmd: 'set_prefs', minimize_to_tray: e.currentTarget.checked });
  });
  document.getElementById('chk-auto-start').addEventListener('change', (e) => {
    send({ cmd: 'set_prefs', auto_start: e.currentTarget.checked });
  });
  document.getElementById('chk-desktop-overlay').addEventListener('change', (e) => {
    send({ cmd: 'set_prefs', overlay_enabled: e.currentTarget.checked });
  });
  document.getElementById('chk-create-desktop-icons').addEventListener('change', (e) => {
    send({ cmd: 'set_prefs', create_desktop_shortcuts: e.currentTarget.checked });
  });
  document.getElementById('btn-toggle-overlay').addEventListener('click', () => {
    send({ cmd: 'set_prefs', overlay_enabled: !(latestState.overlay_enabled !== false) });
  });

  document.getElementById('btn-cancel-queue').addEventListener('click', () => {
    send({ cmd: 'cancel_all_queued' });
  });

  document.getElementById('btn-batch-uninstall').addEventListener('click', () => {
    const ids = (latestState.apps || [])
      .filter((a) => selectedIds.has(a.app_id) && a.status_kind === 'installed')
      .map((a) => a.app_id);
    if (ids.length > 0) openUninstallModal(ids);
  });

  document.getElementById('btn-batch-install').addEventListener('click', () => {
    const targets = [];
    for (const a of (latestState.apps || [])) {
      if (selectedIds.has(a.app_id) && !isLockedStatus(a.status_kind)) {
        const dirEl = document.getElementById('dir-' + a.app_id);
        targets.push({ app_id: a.app_id, custom_dir: dirEl ? dirEl.value : (a.custom_dir || ''), user_edited: userEditedInputs.has(a.app_id) });
      }
    }
    if (targets.length > 0) {
      openInstallModal(targets);
    }
  });

  document.getElementById('chk-all').addEventListener('change', (e) => {
    const check = e.currentTarget.checked;
    for (const a of visibleApps()) {
      if (isLockedStatus(a.status_kind)) continue;
      if (check) selectedIds.add(a.app_id);
      else selectedIds.delete(a.app_id);
    }
    renderAll();
  });

  document.querySelectorAll('.view-tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      activeView = tab.dataset.view;
      renderAll();
    });
  });

  document.getElementById('btn-manage-pins').addEventListener('click', () => {
    pinPickerOpen = !pinPickerOpen;
    renderAll();
  });

  document.querySelectorAll('.filter-tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      document.querySelectorAll('.filter-tab').forEach((t) => t.classList.remove('active'));
      tab.classList.add('active');
      activeFilter = tab.dataset.filter;
      renderAll();
    });
  });

  document.querySelectorAll('.seg-btn[data-lang]').forEach((b) =>
    b.addEventListener('click', () => { if (b.dataset.lang !== curLang) setPrefs(b.dataset.lang, null); }));
  document.querySelectorAll('.seg-btn[data-theme-pick]').forEach((b) =>
    b.addEventListener('click', () => { if (b.dataset.themePick !== curTheme) setPrefs(null, b.dataset.themePick); }));

  const searchEl = document.getElementById('search-input');
  searchEl.addEventListener('input', () => {
    searchQuery = searchEl.value.trim().toLowerCase();
    renderAll();
  });

  window.addEventListener('keydown', (e) => {
    if (activeView !== 'setup') return;
    if (settingsModal.classList.contains('open') || uninstallModal.classList.contains('open') || installModal.classList.contains('open') || nodeVersionModal.classList.contains('open')) return;
    if ((e.key === '/' && document.activeElement.tagName !== 'INPUT') || (e.ctrlKey && e.key.toLowerCase() === 'f')) {
      e.preventDefault();
      searchEl.focus();
      searchEl.select();
    }
  });

  document.getElementById('log-bar').addEventListener('click', () => {
    const dock = document.getElementById('log-dock');
    dock.classList.toggle('open');
    renderAll();
    if (dock.classList.contains('open')) {
      const logBody = document.getElementById('log-body');
      logBody.scrollTop = logBody.scrollHeight;
    }
  });

  document.getElementById('btn-copy').addEventListener('click', (e) => {
    e.stopPropagation();
    send({ cmd: 'copy_logs' });
    const btn = e.currentTarget;
    btn.textContent = T('copied');
    setTimeout(() => { btn.textContent = T('copy'); }, 1400);
  });

  window.__setWizardDir = (val) => {
    const el = document.getElementById('wiz-dir-input');
    if (el) {
      el.value = val;
      userEditedWizDir = false;
      updateWizardSiblingHint();
    }
    renderAll();
  };

  window.__setTerminalDir = (val) => {
    const el = document.getElementById('term-dir');
    if (el) {
      el.value = val;
      userEditedTermInputs.delete('dir');
    }
    renderAll();
  };

  window.__setCustomDir = (appId, val) => {
    const dirEl = document.getElementById('dir-' + appId);
    if (dirEl) {
      dirEl.value = val;
      userEditedInputs.add(appId);
    }
    renderAll();
  };

  window.__resetCustomDir = (appId, val) => {
    const dirEl = document.getElementById('dir-' + appId);
    if (dirEl) dirEl.value = val;
    userEditedInputs.delete(appId);
    renderAll();
  };

  window.__applyBulkDirs = (dirMap) => {
    for (const [appId, val] of Object.entries(dirMap)) {
      const dirEl = document.getElementById('dir-' + appId);
      if (dirEl) {
        dirEl.value = val;
        userEditedInputs.delete(appId);
      }
    }
    renderAll();
  };

  window.__applyState = (state) => {
    latestState = state;
    renderAll();
  };

  window.__focusApp = (appId) => {
    activeView = 'setup';
    expandedIds.add(appId);
    renderAll();
    const row = document.getElementById('row-' + appId);
    if (row) row.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  };

  applyStaticI18n();
  document.getElementById('splash-status').textContent = T('splash');
  document.getElementById('log-latest').textContent = T('logStarting');
  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', () => {
      send({ cmd: 'ready' });
    });
  } else {
    send({ cmd: 'ready' });
  }
