  let pendingUninstallIds = [];
  let pendingInstallTargets = [];

  function closeUninstallModal() {
    pendingUninstallIds = [];
    document.getElementById('uninstall-modal').classList.remove('open');
  }

  function closeInstallModal() {
    pendingInstallTargets = [];
    document.getElementById('install-modal').classList.remove('open');
  }

  function openInstallModal(targets) {
    const apps = latestState.apps || [];
    const items = targets
      .map((target) => ({
        target,
        app: apps.find((a) => a.app_id === target.app_id && !isLockedStatus(a.status_kind)),
      }))
      .filter((x) => !!x.app);
    if (items.length === 0) return;

    pendingInstallTargets = items.map((x) => x.target);

    const isSingle = items.length === 1;
    document.getElementById('install-modal-title').textContent = isSingle
      ? T('confirmInstallSingleTitle', { name: items[0].app.name })
      : T('confirmInstallBatchTitle', { n: items.length });
    document.getElementById('install-modal-desc').textContent = isSingle
      ? T('confirmInstallSingleDesc')
      : T('confirmInstallBatchDesc');
    document.getElementById('install-modal-note').textContent = T('confirmInstallNote');
    document.getElementById('btn-install-cancel').textContent = T('confirmCancel');
    document.getElementById('btn-install-confirm').textContent = isSingle
      ? T('confirmInstallAction')
      : T('confirmInstallBatchAction', { n: items.length });

    const listEl = document.getElementById('install-target-list');
    listEl.innerHTML = items.map(({ app, target }) => {
      const showCustomDir = !app.is_msix && app.custom_dir_supported !== false && target.custom_dir && target.custom_dir.trim();
      const pathText = showCustomDir ? target.custom_dir.trim() : T('confirmInstallDefaultDir');
      const reinstallTag = app.status_kind === 'installed'
        ? `<span class="ver-tag">${escapeHtml(T('confirmInstallReinstallTag'))}</span>`
        : '';
      return `
      <div class="confirm-app-item">
        <div class="app-logo" aria-hidden="true">${iconHtmlFor(app)}</div>
        <div class="confirm-app-meta">
          <div class="confirm-app-name">
            <span>${escapeHtml(app.name)}</span>
            ${reinstallTag}
          </div>
          <div class="confirm-app-path">${escapeHtml(pathText)}</div>
        </div>
      </div>`;
    }).join('');

    document.getElementById('install-modal').classList.add('open');
  }

  let pendingNodeInstallAction = null;
  let nodeVersionDraft = '26';

  function closeNodeVersionModal() {
    pendingNodeInstallAction = null;
    document.getElementById('node-version-modal').classList.remove('open');
  }

  function openNodeVersionModal(onConfirm) {
    pendingNodeInstallAction = onConfirm;
    const input = document.getElementById('node-version-input');
    input.value = nodeVersionDraft;
    document.getElementById('node-version-modal').classList.add('open');
    input.focus();
    input.select();
  }

  function requestAppInstall(payload) {
    if (payload.app_id !== 'nodejs') {
      send(payload);
      return;
    }
    openNodeVersionModal((version) => {
      payload.node_version = version;
      send(payload);
    });
  }

  function requestBatchInstall(payload) {
    const nodeTarget = payload.targets.find((target) => target.app_id === 'nodejs');
    if (!nodeTarget) {
      send(payload);
      return;
    }

    const fnmIndex = payload.targets.findIndex((target) => target.app_id === 'fnm');
    if (fnmIndex > 0) payload.targets.unshift(payload.targets.splice(fnmIndex, 1)[0]);
    openNodeVersionModal((version) => {
      nodeTarget.node_version = version;
      send(payload);
    });
  }

  function confirmNodeVersionInstall() {
    const version = document.getElementById('node-version-input').value.trim();
    if (!version) {
      document.getElementById('node-version-input').focus();
      return;
    }
    nodeVersionDraft = version;
    const action = pendingNodeInstallAction;
    closeNodeVersionModal();
    if (action) action(version);
  }

  function openUninstallModal(appIds) {
    const targets = (latestState.apps || []).filter(
      (a) => appIds.includes(a.app_id) && a.status_kind === 'installed'
    );
    if (targets.length === 0) return;
    pendingUninstallIds = targets.map((a) => a.app_id);

    const isSingle = targets.length === 1;
    document.getElementById('uninstall-modal-title').textContent = isSingle
      ? T('confirmUninstallSingleTitle', { name: targets[0].name })
      : T('confirmUninstallBatchTitle', { n: targets.length });
    document.getElementById('uninstall-modal-desc').textContent = isSingle
      ? T('confirmUninstallSingleDesc')
      : T('confirmUninstallBatchDesc');
    document.getElementById('uninstall-modal-note').textContent = T('confirmUninstallUacNote');
    document.getElementById('btn-uninstall-cancel').textContent = T('confirmCancel');
    document.getElementById('btn-uninstall-confirm').textContent = isSingle
      ? T('confirmUninstallAction')
      : T('confirmUninstallBatchAction', { n: targets.length });

    const listEl = document.getElementById('uninstall-target-list');
    listEl.innerHTML = targets.map((a) => `
      <div class="confirm-app-item">
        <div class="app-logo" aria-hidden="true">${iconHtmlFor(a)}</div>
        <div class="confirm-app-meta">
          <div class="confirm-app-name">
            <span>${escapeHtml(a.name)}</span>
            <span class="ver-tag">${escapeHtml(versionLabel(a.version || ''))}</span>
          </div>
          <div class="confirm-app-path">${escapeHtml(a.install_dir || '—')}</div>
        </div>
      </div>
    `).join('');

    document.getElementById('uninstall-modal').classList.add('open');
  }

