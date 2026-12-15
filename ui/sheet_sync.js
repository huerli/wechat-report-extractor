// 多表汇总同步模块（A1..An → 总表 B）
// 支持多任务管理、在线表/本地 Excel/CSV 源表配置、200+ 自定义字段映射与自动同名匹配、
// 差异预览与保护非空列写入、合并 CSV 导出、从 his-sim-tools 一键导入与每日定时自动同步。

import { initTencentConnection } from './tencent-mcp.js';

const PAGE_SIZE = 50;

function todayDateStr() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

function currentHHMMStr() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  return `${pad(now.getHours())}:${pad(now.getMinutes())}`;
}

function makeDefaultTask(idx = 1) {
  return {
    id: `sync-${Date.now()}-${idx}`,
    name: idx === 1 ? '多表自动汇总任务' : `多表同步任务 ${idx}`,
    use_tencent_mcp: false,
    baseline_time: '',
    advance_baseline: false,
    protect_non_empty: true,
    filtered_only: false,
    sources: [
      {
        id: `src-${Date.now()}-1`,
        name: '源表 1',
        source_kind: 'url',
        url: '',
        sheet_name: '',
        index_col: '',
        time_col: '',
        desc_col: '',
        index_prefix: '',
        filter_col: '',
        filter_value: '',
        enabled: true,
        mappings: [],
      },
    ],
    target: {
      source_kind: 'url',
      url: '',
      sheet_name: '',
      index_col: 'A表序号索引',
    },
    schedule: {
      enabled: false,
      daily_time: '08:45',
      last_run_date: '',
      last_run_at: '',
      last_status: '',
    },
  };
}

function cloneTask(t) {
  return JSON.parse(JSON.stringify(t));
}

export function initSheetSync({
  invoke,
  tauriCore,
  showToast,
  formatErr,
  openOnlineSheetLoginWindow,
  getSavedOnlineTargets,
}) {
  const dom = {
    btnOpen: document.getElementById('btnOpenSheetSync'),
    dialog: document.getElementById('sheetSyncDialog'),
    btnClose: document.getElementById('btnCloseSheetSync'),
    btnCancel: document.getElementById('btnCancelSheetSync'),
    tabs: Array.from(document.querySelectorAll('#sheetSyncDialog .sync-tab')),
    tabConfig: document.getElementById('syncTabConfig'),
    previewHint: document.getElementById('syncPreviewHint'),
    tabPreview: document.getElementById('syncTabPreview'),
    tabLogs: document.getElementById('syncTabLogs'),
    statusBar: document.getElementById('syncStatusBar'),

    taskSelect: document.getElementById('syncTaskSelect'),
    btnNewTask: document.getElementById('btnSyncNewTask'),
    btnImportHis: document.getElementById('btnSyncImportHis'),
    btnSaveTask: document.getElementById('btnSyncSaveTask'),
    btnDeleteTask: document.getElementById('btnSyncDeleteTask'),

    lastRunHint: document.getElementById('syncLastRunHint'),
    taskName: document.getElementById('syncTaskName'),
    baselineTime: document.getElementById('syncBaselineTime'),
    protectNonEmpty: document.getElementById('syncProtectNonEmpty'),
    filteredOnly: document.getElementById('syncFilteredOnly'),
    advanceBaseline: document.getElementById('syncAdvanceBaseline'),
    schedEnabled: document.getElementById('syncSchedEnabled'),
    notifyChat: document.getElementById('syncNotifyChat'),
    schedTime: document.getElementById('syncSchedTime'),

    sourcesTitle: document.getElementById('syncSourcesTitle'),
    btnAddFromTargets: document.getElementById('btnSyncAddFromTargets'),
    btnAddSource: document.getElementById('btnSyncAddSource'),
    sourcesList: document.getElementById('syncSourcesList'),

    btnPickTargetFile: document.getElementById('btnSyncPickTargetFile'),
    btnOpenTargetWeb: document.getElementById('btnSyncOpenTargetWeb'),
    targetUrl: document.getElementById('syncTargetUrl'),
    targetSheet: document.getElementById('syncTargetSheet'),
    targetIndexCol: document.getElementById('syncTargetIndexCol'),

    statsGrid: document.getElementById('syncStatsGrid'),
    previewBody: document.getElementById('syncPreviewBody'),
    btnExportMergedCsv: document.getElementById('btnSyncExportMergedCsv'),
    btnApplyPlan: document.getElementById('btnSyncApplyPlan'),

    btnRefreshLogs: document.getElementById('btnSyncRefreshLogs'),
    logsBody: document.getElementById('syncLogsBody'),

    btnPreviewNow: document.getElementById('btnSyncPreviewNow'),
    btnRunNow: document.getElementById('btnSyncRunNow'),

    mapDialog: document.getElementById('sheetSyncMappingsDialog'),
    mapTitle: document.getElementById('syncMappingsTitle'),
    btnCloseMap: document.getElementById('btnCloseSyncMappings'),
    btnCancelMap: document.getElementById('btnCancelSyncMappings'),
    btnSaveMap: document.getElementById('btnSaveSyncMappings'),
    btnAutoMap: document.getElementById('btnSyncAutoMap'),
    btnAddMapRow: document.getElementById('btnSyncAddMappingRow'),
    btnImportMapCsv: document.getElementById('btnSyncImportMappingsCsv'),
    btnExportMapCsv: document.getElementById('btnSyncExportMappingsCsv'),
    btnClearMap: document.getElementById('btnSyncClearMappings'),
    mapHint: document.getElementById('syncMappingsHint'),
    mapBody: document.getElementById('syncMappingsBody'),
    mapPageInfo: document.getElementById('syncMappingsPageInfo'),
    btnMapPrev: document.getElementById('btnSyncMapPrev'),
    btnMapNext: document.getElementById('btnSyncMapNext'),
  };

  if (!dom.btnOpen || !dom.dialog) return;

  const localState = {
    tasks: [],
    logs: [],
    activeTaskId: null,
    draft: null,
    lastPlan: null,
    lastPlanTask: null,
    busy: false,
    schedulerBusy: false,
    mapSourceIndex: -1,
    mapDraft: [],
    mapPage: 0,
  };

  let connectionState = { busy: false, blocked: false };
  const connection = initTencentConnection(document.getElementById('syncTencentConnection'), invoke, state => {
    connectionState = state;
    if (state.changed) clearPreview('腾讯文档授权已变更，请重新预览差异。');
    setBusy(localState.busy);
  });

  function setStatus(msg, tone = 'normal') {
    dom.statusBar.textContent = msg;
    dom.statusBar.className = tone === 'ok'
      ? 'sync-status-bar ok'
      : tone === 'err'
        ? 'sync-status-bar err'
        : 'sync-status-bar';
  }

  function setBusy(flag) {
    localState.busy = flag;
    dom.btnPreviewNow.disabled = flag || connectionState.busy || connectionState.blocked;
    dom.btnRunNow.disabled = dom.btnPreviewNow.disabled;
    dom.btnSaveTask.disabled = flag;
    dom.btnImportHis.disabled = flag;
    dom.btnOpen.disabled = flag;
    dom.tabConfig.inert = flag;
    const plan = localState.lastPlan;
    dom.btnApplyPlan.disabled = dom.btnPreviewNow.disabled || !canApply(plan);
    dom.btnExportMergedCsv.disabled = flag || !plan;
  }

  function canApply(plan) {
    const s = plan?.summary;
    return Boolean(plan?.id && !plan.applied && (s?.insert_count || s?.update_count || s?.new_header_count));
  }

  function clearPreview(reason = '配置已变更，请重新预览差异。') {
    if (!localState.lastPlan) return;
    const previewId = localState.lastPlan.id;
    localState.lastPlan = null;
    localState.lastPlanTask = null;
    dom.btnApplyPlan.disabled = true;
    dom.btnExportMergedCsv.disabled = true;
    dom.btnApplyPlan.textContent = '确认写入总表 B';
    dom.statsGrid.replaceChildren();
    dom.previewHint.textContent = '';
    const cell = document.createElement('td');
    cell.colSpan = 5;
    cell.className = 'sync-empty-cell';
    cell.textContent = reason;
    dom.previewBody.replaceChildren(document.createElement('tr'));
    dom.previewBody.firstChild.append(cell);
    void invoke('wre_sheet_sync_discard', { previewId }).catch(() => {});
  }

  function switchTab(tabName) {
    dom.tabs.forEach((b) => b.classList.toggle('active', b.dataset.syncTab === tabName));
    dom.tabConfig.classList.toggle('hidden', tabName !== 'config');
    dom.tabPreview.classList.toggle('hidden', tabName !== 'preview');
    dom.tabLogs.classList.toggle('hidden', tabName !== 'logs');
  }

  function updateTopbarBadge() {
    const scheduled = localState.tasks.filter(
      (t) => t.schedule?.enabled && t.target?.url?.trim() && (t.sources || []).some((s) => s.enabled !== false && s.url?.trim()),
    );
    if (scheduled.length === 1) {
      dom.btnOpen.textContent = `多表同步 · ${scheduled[0].schedule.daily_time || '08:45'}`;
    } else if (scheduled.length > 1) {
      dom.btnOpen.textContent = `多表同步 · ${scheduled.length} 定时`;
    } else {
      dom.btnOpen.textContent = '多表同步';
    }
  }

  function syncDraftFromHeaderInputs() {
    if (!localState.draft) return;
    const d = localState.draft;
    d.name = dom.taskName.value.trim();
    d.use_tencent_mcp = connection.enabled;
    d.baseline_time = dom.baselineTime.value.trim();
    d.protect_non_empty = dom.protectNonEmpty.checked;
    d.filtered_only = dom.filteredOnly.checked;
    d.advance_baseline = dom.advanceBaseline.checked;
    d.notify_chat = dom.notifyChat.value.trim();
    d.schedule = d.schedule || {};
    d.schedule.enabled = dom.schedEnabled.checked;
    d.schedule.daily_time = dom.schedTime.value || '08:45';
    d.target = d.target || {};
    d.target.url = dom.targetUrl.value.trim();
    d.target.source_kind = /^https?:\/\//i.test(d.target.url) ? 'url' : 'file';
    d.target.sheet_name = dom.targetSheet.value.trim();
    d.target.index_col = dom.targetIndexCol.value.trim() || 'A表序号索引';
  }

  function renderTaskSelect() {
    dom.taskSelect.innerHTML = '';
    const list = localState.tasks;
    if (!list.length) {
      dom.taskSelect.add(new Option(localState.draft?.name || '新建同步任务（未保存）', localState.draft?.id || '__new__'));
      dom.btnDeleteTask.disabled = true;
      return;
    }
    for (const t of list) {
      const sched = t.schedule?.enabled ? ` [每日 ${t.schedule.daily_time || '08:45'}]` : '';
      dom.taskSelect.add(new Option(`${t.name || t.id}${sched}`, t.id));
    }
    if (localState.draft && !list.some((t) => t.id === localState.draft.id)) {
      dom.taskSelect.add(new Option(`${localState.draft.name || '未保存新任务'}（未保存）`, localState.draft.id));
    }
    dom.taskSelect.value = localState.draft?.id || list[0].id;
    dom.btnDeleteTask.disabled = !list.some((t) => t.id === localState.draft?.id);
  }

  function renderSourcesList() {
    clearPreview();
    const d = localState.draft;
    if (!d) return;
    const sources = d.sources || [];
    dom.sourcesTitle.textContent = `源表列表（共 ${sources.length} 张表，支持在线文档或本地 Excel/CSV）`;
    dom.sourcesList.innerHTML = '';
    if (!sources.length) {
      dom.sourcesList.innerHTML = '<div class="config-empty">尚未添加源表，请点击右上角「+ 新增源表」或「从常用表添加」。</div>';
      return;
    }
    sources.forEach((src, idx) => {
      const card = document.createElement('div');
      card.className = 'config-card';

      const row1 = document.createElement('div');
      row1.className = 'config-card-row';

      const en = document.createElement('input');
      en.type = 'checkbox';
      en.checked = src.enabled !== false;
      en.title = '是否启用该源表参与同步';
      en.addEventListener('change', () => { src.enabled = en.checked; });

      const nameIn = document.createElement('input');
      nameIn.type = 'text';
      nameIn.className = 'w-name';
      nameIn.placeholder = '源表简称（如：广铁台账）';
      nameIn.value = src.name || '';
      nameIn.addEventListener('input', () => { src.name = nameIn.value; });

      const urlIn = document.createElement('input');
      urlIn.type = 'text';
      urlIn.className = 'grow';
      urlIn.placeholder = '在线表格链接（腾讯/金山/钉钉）或本地 Excel/CSV 文件路径';
      urlIn.value = src.url || '';
      urlIn.addEventListener('input', () => {
        src.url = urlIn.value;
        src.source_kind = /^https?:\/\//i.test(urlIn.value.trim()) ? 'url' : 'file';
      });

      const pickBtn = document.createElement('button');
      pickBtn.type = 'button';
      pickBtn.className = 'btn btn-secondary btn-sm';
      pickBtn.textContent = '选文件';
      pickBtn.addEventListener('click', async () => {
        try {
          const picked = await invoke('wre_sheet_sync_pick_file');
          if (!picked) return;
          clearPreview();
          src.url = picked;
          src.source_kind = 'file';
          urlIn.value = picked;
          if (!src.name || /^源表\s*\d*$/.test(src.name)) {
            const base = picked.split(/[\\/]/).pop()?.replace(/\.[^.]+$/, '') || '';
            if (base) { src.name = base; nameIn.value = base; }
          }
        } catch (err) {
          showToast(formatErr(err), 'err');
        }
      });

      const openBtn = document.createElement('button');
      openBtn.type = 'button';
      openBtn.className = 'btn btn-secondary btn-sm';
      openBtn.textContent = '登录网页';
      openBtn.addEventListener('click', () => {
        const u = (src.url || '').trim();
        if (!/^https?:\/\//i.test(u)) {
          showToast('仅在线文档链接支持打开内置登录窗口。', 'warn');
          return;
        }
        openOnlineSheetLoginWindow(u);
      });

      const mapBtn = document.createElement('button');
      mapBtn.type = 'button';
      mapBtn.className = 'btn btn-secondary btn-sm';
      const mapCnt = (src.mappings || []).length;
      mapBtn.textContent = mapCnt > 0 ? `字段映射 (${mapCnt})` : '字段映射 (自动)';
      mapBtn.title = '留空时自动按同名/同义列匹配；也可自定义 200+ 列映射与清洗规则';
      mapBtn.addEventListener('click', () => openMappingsDialog(idx));

      const delBtn = document.createElement('button');
      delBtn.type = 'button';
      delBtn.className = 'btn btn-ghost btn-sm sync-del-btn';
      delBtn.textContent = '删除';
      delBtn.addEventListener('click', () => {
        sources.splice(idx, 1);
        renderSourcesList();
      });

      row1.append(en, nameIn, urlIn, pickBtn, openBtn, mapBtn, delBtn);

      const grid = document.createElement('div');
      grid.className = 'sync-source-grid';
      const mkSub = (label, key, placeholder) => {
        const lab = document.createElement('label');
        lab.append(document.createTextNode(label));
        const inp = document.createElement('input');
        inp.type = 'text';
        inp.value = src[key] || '';
        inp.placeholder = placeholder;
        inp.addEventListener('input', () => { src[key] = inp.value; });
        lab.append(inp);
        return lab;
      };
      grid.append(
        mkSub('工作表名（留空默认当前表）', 'sheet_name', '例如：调防运维台账'),
        mkSub('筛选列（勾选仅汇总筛选行时生效）', 'filter_col', '例如：是否需要研发支持'),
        mkSub('筛选值（多个用逗号分隔）', 'filter_value', '例如：是'),
        mkSub('源表序号列（留空自动识别）', 'index_col', '默认：序号 / ID / 行号'),
        mkSub('源表时间列（用于基线过滤）', 'time_col', '默认：报活时间 / 发生时间'),
        mkSub('索引前缀（多表留空自动按表名生成）', 'index_prefix', '例如：广铁-'),
      );

      card.append(row1, grid);
      dom.sourcesList.appendChild(card);
    });
  }

  function renderDraftToForm() {
    const d = localState.draft;
    if (!d) return;
    renderTaskSelect();
    dom.taskName.value = d.name || '';
    connection.select(Boolean(d.use_tencent_mcp));
    dom.baselineTime.value = d.baseline_time || '';
    dom.protectNonEmpty.checked = d.protect_non_empty !== false;
    dom.filteredOnly.checked = Boolean(d.filtered_only);
    dom.advanceBaseline.checked = Boolean(d.advance_baseline);
    dom.schedEnabled.checked = Boolean(d.schedule?.enabled);
    dom.notifyChat.value = d.notify_chat || '';
    dom.schedTime.value = d.schedule?.daily_time || '08:45';
    dom.targetUrl.value = d.target?.url || '';
    dom.targetSheet.value = d.target?.sheet_name || '';
    dom.targetIndexCol.value = d.target?.index_col || 'A表序号索引';
    dom.lastRunHint.textContent = d.schedule?.last_run_at
      ? `上次执行：${d.schedule.last_run_at} · ${d.schedule.last_status || ''}`
      : '';
    renderSourcesList();
  }

  function renderPreview(plan) {
    localState.lastPlan = plan;
    const s = plan?.summary || {};
    dom.statsGrid.innerHTML = '';
    [
      ['源表总行数', s.total_source_rows ?? 0],
      ['新增行', s.insert_count ?? 0],
      ['更新行', s.update_count ?? 0],
      ['无变化跳过', s.unchanged_count ?? 0],
      ['基线前跳过', s.skipped_baseline ?? 0],
      ['保护已填格', s.protected_cells ?? 0],
    ].forEach(([label, val]) => {
      const box = document.createElement('div');
      box.className = 'sync-stat';
      const sp = document.createElement('span');
      sp.textContent = label;
      const st = document.createElement('strong');
      st.textContent = String(val);
      box.append(sp, st);
      dom.statsGrid.appendChild(box);
    });

    dom.previewBody.innerHTML = '';
    const inserts = plan?.inserts || [];
    const updates = plan?.updates || [];
    for (const item of inserts.slice(0, 150)) {
      const tr = document.createElement('tr');
      const tdAct = document.createElement('td');
      const badge = document.createElement('span');
      badge.className = 'sync-badge insert';
      badge.textContent = '新增';
      tdAct.appendChild(badge);
      const tdSrc = document.createElement('td');
      tdSrc.textContent = `${item.source_name || '源表'} · 第 ${item.source_row} 行`;
      const tdKey = document.createElement('td');
      tdKey.textContent = item.key || '';
      const tdRow = document.createElement('td');
      tdRow.textContent = `第 ${item.target_row} 行`;
      const tdDetail = document.createElement('td');
      for (const f of item.fields || []) {
        const pill = document.createElement('span');
        pill.className = 'sync-diff-pill';
        const b = document.createElement('b');
        b.textContent = `${f.col_name}: `;
        pill.append(b, document.createTextNode(String(f.value ?? '').slice(0, 48)));
        tdDetail.appendChild(pill);
      }
      tr.append(tdAct, tdSrc, tdKey, tdRow, tdDetail);
      dom.previewBody.appendChild(tr);
    }
    for (const item of updates.slice(0, 150)) {
      const tr = document.createElement('tr');
      const tdAct = document.createElement('td');
      const badge = document.createElement('span');
      badge.className = 'sync-badge update';
      badge.textContent = '更新';
      tdAct.appendChild(badge);
      const tdSrc = document.createElement('td');
      tdSrc.textContent = `${item.source_name || '源表'} · 第 ${item.source_row} 行`;
      const tdKey = document.createElement('td');
      tdKey.textContent = item.key || '';
      const tdRow = document.createElement('td');
      tdRow.textContent = `第 ${item.target_row} 行`;
      const tdDetail = document.createElement('td');
      for (const ch of (item.changes || []).slice(0, 10)) {
        const pill = document.createElement('span');
        pill.className = 'sync-diff-pill';
        const b = document.createElement('b');
        b.textContent = `${ch.col_name}: `;
        pill.append(b, document.createTextNode(`${ch.old || '(空)'} → ${ch.new || '(空)'}`));
        tdDetail.appendChild(pill);
      }
      tr.append(tdAct, tdSrc, tdKey, tdRow, tdDetail);
      dom.previewBody.appendChild(tr);
    }
    if (!dom.previewBody.children.length) {
      const message = s.new_header_count
        ? `仅新增 ${s.new_header_count} 列表头，无数据行变更。`
        : '当前没有需要新增或更新的记录。';
      dom.previewBody.innerHTML = `<tr><td colspan="5" class="sync-empty-cell">${message}</td></tr>`;
    }

    const limited = inserts.length < s.insert_count || updates.length < s.update_count;
    dom.previewHint.textContent = [
      plan.applied ? '已执行，继续写入请重新预览' : canApply(plan) ? '待确认' : '无待写入数据',
      limited ? '新增、更新各展示前 150 行' : '',
      s.skipped_no_key ? `空行或缺少序号 ${s.skipped_no_key} 行` : '',
    ].filter(Boolean).join(' · ');
    dom.btnApplyPlan.textContent = plan.applied ? '已执行' : canApply(plan)
      ? `确认写入总表 B（新增 ${s.insert_count} / 更新 ${s.update_count}）`
      : '总表 B 已是最新';
  }

  function renderLogs() {
    dom.logsBody.innerHTML = '';
    if (!localState.logs.length) {
      dom.logsBody.innerHTML = '<tr><td colspan="8" class="sync-empty-cell">暂无同步日志</td></tr>';
      return;
    }
    for (const row of localState.logs) {
      const tr = document.createElement('tr');
      const cells = [
        row.time || '',
        row.task_name || '',
        row.trigger === 'schedule' ? '每日定时' : '手动',
        String(row.insert_count ?? 0),
        String(row.update_count ?? 0),
        String(row.unchanged_count ?? 0),
        String(row.skipped_baseline ?? 0),
        [row.message || (row.ok ? '成功' : '失败'), row.notification].filter(Boolean).join(' · '),
      ];
      cells.forEach((txt, i) => {
        const td = document.createElement('td');
        if (i === 7 && row.ok === false) {
          const badge = document.createElement('span');
          badge.className = 'sync-badge err';
          badge.textContent = txt;
          td.appendChild(badge);
        } else {
          td.textContent = txt;
        }
        tr.appendChild(td);
      });
      dom.logsBody.appendChild(tr);
    }
  }

  async function reloadData(preferTaskId = null) {
    const res = await invoke('wre_sheet_sync_list');
    localState.tasks = Array.isArray(res?.tasks) ? res.tasks : [];
    localState.logs = Array.isArray(res?.logs) ? res.logs : [];
    updateTopbarBadge();
    renderLogs();
    const targetId = preferTaskId || localState.activeTaskId;
    const matched = localState.tasks.find((t) => t.id === targetId) || localState.tasks[0];
    if (matched) {
      localState.activeTaskId = matched.id;
      localState.draft = cloneTask(matched);
    } else if (!localState.draft) {
      localState.draft = makeDefaultTask(1);
      localState.activeTaskId = localState.draft.id;
    }
    renderDraftToForm();
  }

  async function saveCurrentDraft(silent = false) {
    syncDraftFromHeaderInputs();
    const d = localState.draft;
    if (!d.name) d.name = '多表自动汇总任务';
    const res = await invoke('wre_sheet_sync_save_task', { task: d });
    localState.tasks = Array.isArray(res?.tasks) ? res.tasks : localState.tasks;
    if (res?.task) {
      localState.draft = cloneTask(res.task);
      localState.activeTaskId = res.task.id;
    }
    updateTopbarBadge();
    renderDraftToForm();
    if (!silent) {
      setStatus(`已保存多表同步任务「${localState.draft.name}」。`, 'ok');
      showToast(`已保存多表同步任务「${localState.draft.name}」。`, 'ok');
    }
    return localState.draft;
  }

  // ===== Field Mappings Editor Modal (50 rows/page) =====
  function renderMappingsTable() {
    const list = localState.mapDraft;
    const totalPages = Math.max(1, Math.ceil(list.length / PAGE_SIZE));
    if (localState.mapPage >= totalPages) localState.mapPage = totalPages - 1;
    if (localState.mapPage < 0) localState.mapPage = 0;
    const start = localState.mapPage * PAGE_SIZE;
    const slice = list.slice(start, start + PAGE_SIZE);

    dom.mapBody.innerHTML = '';
    if (!slice.length) {
      dom.mapBody.innerHTML = '<tr><td colspan="6" class="sync-empty-cell">当前未配置自定义映射，同步时将自动按同名/同义列名匹配（可点上方「一键自动匹配列名」读取表头后微调）。</td></tr>';
    } else {
      slice.forEach((m, offset) => {
        const realIdx = start + offset;
        const tr = document.createElement('tr');

        const inSrc = document.createElement('input');
        inSrc.type = 'text';
        inSrc.value = m.source_col || '';
        inSrc.placeholder = '源表列名';
        inSrc.addEventListener('input', () => { m.source_col = inSrc.value; });

        const inTgt = document.createElement('input');
        inTgt.type = 'text';
        inTgt.value = m.target_col || '';
        inTgt.placeholder = '总表 B 列名';
        inTgt.addEventListener('input', () => { m.target_col = inTgt.value; });

        const selTrans = document.createElement('select');
        [
          ['none', '原样拷贝'],
          ['clean_loco', '标准化车号'],
          ['clean_time', '标准化时间'],
          ['constant', '固定常量值'],
        ].forEach(([val, label]) => selTrans.add(new Option(label, val)));
        selTrans.value = m.transform || 'none';
        selTrans.addEventListener('change', () => { m.transform = selTrans.value; });

        const inDef = document.createElement('input');
        inDef.type = 'text';
        inDef.value = m.default_value || '';
        inDef.placeholder = '空值兜底 / 常量';
        inDef.addEventListener('input', () => { m.default_value = inDef.value; });

        const selProt = document.createElement('select');
        [
          ['', '跟随任务'],
          ['true', '保护非空'],
          ['false', '允许覆盖'],
        ].forEach(([val, label]) => selProt.add(new Option(label, val)));
        selProt.value = m.protect_non_empty === true ? 'true' : (m.protect_non_empty === false ? 'false' : '');
        selProt.addEventListener('change', () => {
          m.protect_non_empty = selProt.value === 'true' ? true : (selProt.value === 'false' ? false : null);
        });

        const delBtn = document.createElement('button');
        delBtn.type = 'button';
        delBtn.className = 'btn btn-ghost btn-sm sync-del-btn';
        delBtn.textContent = '删';
        delBtn.addEventListener('click', () => {
          list.splice(realIdx, 1);
          renderMappingsTable();
        });

        const td1 = document.createElement('td'); td1.appendChild(inSrc);
        const td2 = document.createElement('td'); td2.appendChild(inTgt);
        const td3 = document.createElement('td'); td3.appendChild(selTrans);
        const td4 = document.createElement('td'); td4.appendChild(inDef);
        const td5 = document.createElement('td'); td5.appendChild(selProt);
        const td6 = document.createElement('td'); td6.appendChild(delBtn);
        tr.append(td1, td2, td3, td4, td5, td6);
        dom.mapBody.appendChild(tr);
      });
    }

    dom.mapPageInfo.textContent = `共 ${list.length} 条映射 · 第 ${localState.mapPage + 1} / ${totalPages} 页`;
    dom.btnMapPrev.disabled = localState.mapPage <= 0;
    dom.btnMapNext.disabled = localState.mapPage >= totalPages - 1;
  }

  function openMappingsDialog(srcIndex) {
    syncDraftFromHeaderInputs();
    const src = localState.draft?.sources?.[srcIndex];
    if (!src) return;
    localState.mapSourceIndex = srcIndex;
    localState.mapDraft = (src.mappings || []).map((m) => ({ ...m }));
    localState.mapPage = 0;
    dom.mapTitle.textContent = `字段映射 — ${src.name || `源表 ${srcIndex + 1}`}`;
    dom.mapHint.className = 'sync-status-bar';
    dom.mapHint.textContent = '支持 200+ 列映射（每页 50 行）。若列表为空，同步时自动按同名/同义表头匹配源表与总表 B。';
    renderMappingsTable();
    dom.mapDialog.showModal();
  }

  // ===== Preview & Execute =====
  async function runPreview() {
    if (localState.busy) return;
    setBusy(true);
    try {
      const task = await saveCurrentDraft(true);
      const progress = new tauriCore.Channel();
      progress.onmessage = (payload) => {
        if (payload?.message) setStatus(payload.message);
      };
      setStatus('正在读取源表与目标总表 B 并计算增量差异…');
      const plan = await invoke('wre_sheet_sync_preview', { task, progress });
      if (!dom.dialog.open) {
        await invoke('wre_sheet_sync_discard', { previewId: plan.id });
        return;
      }
      localState.lastPlanTask = cloneTask(task);
      renderPreview(plan);
      const s = plan.summary || {};
      const example = s.duplicate_example;
      const duplicateNote = s.skipped_duplicate
        ? ` 同表同序号只取最后一行，已跳过 ${s.skipped_duplicate} 行。`
          + (example ? `${example.source_name} 索引「${example.key}」取第 ${example.kept_row} 行。` : '')
        : '';
      setStatus(
        `差异计算完成：源表 ${s.total_source_rows ?? 0} 行，预计新增 ${s.insert_count ?? 0} 行、更新 ${s.update_count ?? 0} 行（保护已填格 ${s.protected_cells ?? 0} 处）。${duplicateNote}`,
        'ok',
      );
      switchTab('preview');
    } catch (err) {
      const msg = formatErr(err);
      setStatus(msg, 'err');
      showToast(`预览多表同步差异失败：${msg}`, 'err', 5500);
    } finally {
      setBusy(false);
    }
  }

  async function runExecute({ useLastPlan = false, trigger = 'manual', explicitTask = null } = {}) {
    if (localState.busy) return null;
    const manual = trigger === 'manual';
    if (useLastPlan && !canApply(localState.lastPlan)) return null;
    setBusy(true);
    try {
      let task = explicitTask;
      if (useLastPlan) {
        syncDraftFromHeaderInputs();
        if (JSON.stringify(localState.draft) !== JSON.stringify(localState.lastPlanTask)) {
          clearPreview();
          setStatus('配置已变更，请重新预览差异。', 'err');
          return null;
        }
        task = localState.lastPlanTask;
      } else if (!task) {
        task = await saveCurrentDraft(true);
      } else if (task.target.url === localState.lastPlanTask?.target.url) {
        clearPreview('定时同步已启动，请在完成后重新预览。');
      }
      const progress = new tauriCore.Channel();
      progress.onmessage = (payload) => {
        if (payload?.message && trigger === 'manual') setStatus(payload.message);
      };
      if (trigger === 'manual') {
        setStatus(useLastPlan ? '正在按预览结果写入目标总表 B…' : '正在读取源表与目标总表 B 并执行增量同步…');
      }
      const res = await invoke('wre_sheet_sync_execute', {
        task,
        previewId: useLastPlan ? localState.lastPlan.id : null,
        trigger,
        progress,
      });
      if (Array.isArray(res?.tasks)) localState.tasks = res.tasks;
      if (Array.isArray(res?.logs)) localState.logs = res.logs;
      const updated = localState.tasks.find((t) => t.id === task.id);
      if (manual) {
        if (updated) localState.draft = cloneTask(updated);
        renderDraftToForm();
        if (res?.plan) {
          if (dom.dialog.open) {
            localState.lastPlanTask = cloneTask(updated || task);
            renderPreview(res.plan);
          } else {
            await invoke('wre_sheet_sync_discard', { previewId: res.plan.id });
          }
        }
      } else if (updated && localState.draft?.id === task.id) {
        refreshSchedule(updated, task);
      }
      updateTopbarBadge();
      renderLogs();
      const label = [res?.statusLabel || '多表同步完成。', res?.notification].filter(Boolean).join(' · ');
      if (trigger === 'manual') {
        setStatus(label, 'ok');
        showToast(label, 'ok', 5200);
      } else {
        showToast(`[定时多表同步] ${task.name}：${label}`, 'ok', 5200);
      }
      return res;
    } catch (err) {
      const msg = formatErr(err);
      if (trigger === 'manual') {
        setStatus(msg, 'err');
        showToast(`多表同步失败：${msg}`, 'err', 5800);
      } else {
        showToast(`[定时多表同步] 失败：${msg}`, 'warn', 5800);
      }
      if (manual) clearPreview('同步未完成，请核对后重新预览。');
      try {
        const data = await invoke('wre_sheet_sync_list');
        localState.tasks = data.tasks;
        localState.logs = data.logs;
        const current = data.tasks.find((t) => t.id === localState.draft?.id);
        if (current) refreshSchedule(current);
        renderLogs();
        updateTopbarBadge();
      } catch { /* 保留原始错误 */ }
      return null;
    } finally {
      setBusy(false);
    }
  }

  // Keep unsaved edits when a scheduled run finishes in the background.
  function refreshSchedule(updated, previous) {
    const { last_run_date, last_run_at, last_status } = updated.schedule;
    Object.assign(localState.draft.schedule, { last_run_date, last_run_at, last_status });
    if (previous && dom.baselineTime.value.trim() === previous.baseline_time) {
      localState.draft.baseline_time = updated.baseline_time;
      dom.baselineTime.value = updated.baseline_time;
    }
    dom.lastRunHint.textContent = last_run_at ? `上次执行：${last_run_at} · ${last_status}` : '';
  }

  // ===== Event Bindings =====
  dom.tabConfig.addEventListener('input', () => clearPreview());
  dom.tabConfig.addEventListener('change', () => clearPreview());
  dom.dialog.addEventListener('close', () => {
    connection.clearSecret();
    clearPreview('请重新预览差异。');
  });
  dom.btnOpen.addEventListener('click', async () => {
    try {
      await connection.refresh();
      await reloadData();
      switchTab('config');
      dom.dialog.showModal();
    } catch (err) {
      showToast(`打开多表同步窗口失败：${formatErr(err)}`, 'err');
    }
  });
  dom.btnClose.addEventListener('click', () => dom.dialog.close());
  dom.btnCancel.addEventListener('click', () => dom.dialog.close());

  for (const tabBtn of dom.tabs) {
    tabBtn.addEventListener('click', () => switchTab(tabBtn.dataset.syncTab));
  }

  dom.taskSelect.addEventListener('change', () => {
    const id = dom.taskSelect.value;
    const found = localState.tasks.find((t) => t.id === id);
    if (found) {
      localState.activeTaskId = found.id;
      localState.draft = cloneTask(found);
      renderDraftToForm();
    }
  });

  dom.btnNewTask.addEventListener('click', () => {
    localState.draft = makeDefaultTask(localState.tasks.length + 1);
    localState.activeTaskId = localState.draft.id;
    renderDraftToForm();
    setStatus('已创建空白同步任务草稿，填写源表与目标总表 B 后点击「保存任务」。');
  });

  dom.btnSaveTask.addEventListener('click', async () => {
    try {
      await saveCurrentDraft(false);
    } catch (err) {
      const msg = formatErr(err);
      setStatus(msg, 'err');
      showToast(msg, 'err');
    }
  });

  dom.btnDeleteTask.addEventListener('click', async () => {
    const id = localState.draft?.id;
    if (!id || !localState.tasks.some((t) => t.id === id)) return;
    if (!window.confirm(`确定删除同步任务「${localState.draft.name || id}」吗？`)) return;
    try {
      const res = await invoke('wre_sheet_sync_delete_task', { id });
      localState.tasks = Array.isArray(res?.tasks) ? res.tasks : [];
      localState.draft = localState.tasks[0] ? cloneTask(localState.tasks[0]) : makeDefaultTask(1);
      localState.activeTaskId = localState.draft.id;
      updateTopbarBadge();
      renderDraftToForm();
      setStatus('已删除该同步任务。', 'ok');
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  dom.btnImportHis.addEventListener('click', async () => {
    try {
      const res = await invoke('wre_sheet_sync_import_his_sim');
      localState.tasks = Array.isArray(res?.tasks) ? res.tasks : localState.tasks;
      localState.logs = Array.isArray(res?.logs) ? res.logs : localState.logs;
      updateTopbarBadge();
      renderLogs();
      if (res?.importedTasks > 0 && localState.tasks.length) {
        const newest = localState.tasks[localState.tasks.length - 1];
        localState.activeTaskId = newest.id;
        localState.draft = cloneTask(newest);
        renderDraftToForm();
        const msg = `已从本机 his-sim-tools 导入 ${res.importedTasks} 个多表同步任务${res.importedLogs ? `与 ${res.importedLogs} 条历史日志` : ''}！`;
        setStatus(msg, 'ok');
        showToast(msg, 'ok', 5000);
      } else {
        const msg = '已检测本机 his-sim-tools 配置，未发现新的多表同步任务（可能已导入或尚未配置目标总表 B）。';
        setStatus(msg);
        showToast(msg, 'info', 4500);
      }
    } catch (err) {
      const msg = formatErr(err);
      setStatus(msg, 'err');
      showToast(msg, 'warn', 5000);
    }
  });

  dom.btnAddSource.addEventListener('click', () => {
    syncDraftFromHeaderInputs();
    if (!localState.draft) return;
    const n = (localState.draft.sources || []).length + 1;
    localState.draft.sources.push({
      id: `src-${Date.now()}-${n}`,
      name: `源表 ${n}`,
      source_kind: 'url',
      url: '',
      sheet_name: '',
      index_col: '',
      time_col: '',
      desc_col: '',
      index_prefix: '',
      filter_col: '',
      filter_value: '',
      enabled: true,
      mappings: [],
    });
    renderSourcesList();
  });

  dom.btnAddFromTargets.addEventListener('click', () => {
    syncDraftFromHeaderInputs();
    const saved = getSavedOnlineTargets?.() || [];
    if (!saved.length) {
      showToast('尚未在「模型与表格设置 → 在线表格与 OpenAPI」配置常用在线表。', 'warn');
      return;
    }
    const sources = localState.draft.sources || [];
    const existing = new Set(sources.map((s) => `${(s.url || '').trim()}|${(s.sheet_name || '').trim()}`));
    let added = 0;
    for (const t of saved) {
      const u = (t.url || '').trim();
      if (!u) continue;
      const sn = (t.sheetName || '').trim();
      const key = `${u}|${sn}`;
      if (existing.has(key)) continue;
      existing.add(key);
      // Replace the single untouched placeholder row if present
      if (sources.length === 1 && !sources[0].url?.trim()) {
        sources.pop();
      }
      sources.push({
        id: `src-${Date.now()}-${added + 1}`,
        name: t.name || sn || `源表 ${sources.length + 1}`,
        source_kind: 'url',
        url: u,
        sheet_name: sn,
        index_col: '',
        time_col: '',
        desc_col: '',
        index_prefix: '',
        filter_col: '',
        filter_value: '',
        enabled: true,
        mappings: [],
      });
      added++;
    }
    renderSourcesList();
    showToast(added > 0 ? `已从常用在线表导入 ${added} 张源表。` : '所有常用在线表均已在当前源表列表中。', added > 0 ? 'ok' : 'info');
  });

  dom.btnPickTargetFile.addEventListener('click', async () => {
    try {
      const picked = await invoke('wre_sheet_sync_pick_file');
      if (!picked) return;
      clearPreview();
      dom.targetUrl.value = picked;
      if (localState.draft?.target) {
        localState.draft.target.url = picked;
        localState.draft.target.source_kind = 'file';
      }
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  dom.btnOpenTargetWeb.addEventListener('click', () => {
    const u = dom.targetUrl.value.trim();
    if (!/^https?:\/\//i.test(u)) {
      showToast('请先填写有效的目标总表 B 在线链接（https://...）。', 'warn');
      return;
    }
    openOnlineSheetLoginWindow(u);
  });

  dom.btnPreviewNow.addEventListener('click', () => void runPreview());
  dom.btnRunNow.addEventListener('click', () => void runExecute({ useLastPlan: false, trigger: 'manual' }));
  dom.btnApplyPlan.addEventListener('click', () => void runExecute({ useLastPlan: true, trigger: 'manual' }));

  dom.btnExportMergedCsv.addEventListener('click', async () => {
    if (localState.busy || !localState.lastPlan) return;
    setBusy(true);
    try {
      const saved = await invoke('wre_sheet_sync_export_csv', {
        previewId: localState.lastPlan.id,
        nameHint: localState.draft?.name || '总表B合并结果',
      });
      if (saved) {
        setStatus(`已导出合并后总表 CSV：${saved}`, 'ok');
        showToast(`已导出 CSV：${saved}`, 'ok', 4500);
      }
    } catch (err) {
      showToast(formatErr(err), 'err');
    } finally {
      setBusy(false);
    }
  });

  dom.btnRefreshLogs.addEventListener('click', async () => {
    try {
      const res = await invoke('wre_sheet_sync_list');
      localState.logs = Array.isArray(res?.logs) ? res.logs : [];
      renderLogs();
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  // Mapping editor bindings
  dom.btnCloseMap.addEventListener('click', () => dom.mapDialog.close());
  dom.btnCancelMap.addEventListener('click', () => dom.mapDialog.close());
  dom.btnSaveMap.addEventListener('click', () => {
    const src = localState.draft?.sources?.[localState.mapSourceIndex];
    if (src) {
      src.mappings = localState.mapDraft
        .filter((m) => (m.target_col || '').trim())
        .map((m) => ({
          source_col: (m.source_col || '').trim(),
          target_col: (m.target_col || '').trim(),
          transform: m.transform || 'none',
          default_value: m.default_value || '',
          protect_non_empty: m.protect_non_empty ?? null,
        }));
      renderSourcesList();
    }
    dom.mapDialog.close();
  });

  dom.btnAddMapRow.addEventListener('click', () => {
    localState.mapDraft.push({
      source_col: '',
      target_col: '',
      transform: 'none',
      default_value: '',
      protect_non_empty: null,
    });
    localState.mapPage = Math.max(0, Math.ceil(localState.mapDraft.length / PAGE_SIZE) - 1);
    renderMappingsTable();
  });

  dom.btnClearMap.addEventListener('click', () => {
    localState.mapDraft = [];
    localState.mapPage = 0;
    renderMappingsTable();
  });

  dom.btnMapPrev.addEventListener('click', () => {
    if (localState.mapPage > 0) {
      localState.mapPage -= 1;
      renderMappingsTable();
    }
  });
  dom.btnMapNext.addEventListener('click', () => {
    localState.mapPage += 1;
    renderMappingsTable();
  });

  dom.btnAutoMap.addEventListener('click', async () => {
    const src = localState.draft?.sources?.[localState.mapSourceIndex];
    const tgtUrl = dom.targetUrl.value.trim();
    if (!src?.url?.trim() || !tgtUrl) {
      showToast('请先填写当前源表链接/路径与目标总表 B 链接/路径后再自动匹配列名。', 'warn');
      return;
    }
    dom.btnAutoMap.disabled = true;
    dom.mapHint.className = 'sync-status-bar';
    dom.mapHint.textContent = '正在读取源表与目标总表 B 表头并智能匹配…';
    try {
      const res = await invoke('wre_sheet_sync_auto_map', {
        useTencentMcp: connection.enabled,
        sourceUrl: src.url.trim(),
        sourceSheet: (src.sheet_name || '').trim(),
        targetUrl: tgtUrl,
        targetSheet: dom.targetSheet.value.trim(),
        excludeTarget: dom.targetIndexCol.value.trim() || 'A表序号索引',
      });
      localState.mapDraft = Array.isArray(res?.mappings) ? res.mappings : [];
      localState.mapPage = 0;
      renderMappingsTable();
      dom.mapHint.className = 'sync-status-bar ok';
      dom.mapHint.textContent = `自动匹配完成：共匹配 ${localState.mapDraft.length} 列（源表 ${res?.sourceHeaders?.length || 0} 列 → 总表 B ${res?.targetHeaders?.length || 0} 列）。`;
    } catch (err) {
      dom.mapHint.className = 'sync-status-bar err';
      dom.mapHint.textContent = formatErr(err);
    } finally {
      dom.btnAutoMap.disabled = false;
    }
  });

  dom.btnImportMapCsv.addEventListener('click', async () => {
    try {
      const imported = await invoke('wre_sheet_sync_import_mappings_csv');
      if (!imported) return;
      localState.mapDraft = imported;
      localState.mapPage = 0;
      renderMappingsTable();
      dom.mapHint.className = 'sync-status-bar ok';
      dom.mapHint.textContent = `已从 CSV 导入 ${imported.length} 条字段映射。`;
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  dom.btnExportMapCsv.addEventListener('click', async () => {
    try {
      const saved = await invoke('wre_sheet_sync_export_mappings_csv', {
        mappings: localState.mapDraft,
      });
      if (saved) {
        showToast(`已导出字段映射 CSV：${saved}`, 'ok', 4200);
      }
    } catch (err) {
      showToast(formatErr(err), 'err');
    }
  });

  // ===== Daily Background Scheduler =====
  async function tickDailyScheduler() {
    if (localState.schedulerBusy || localState.busy || connectionState.busy) return;
    const today = todayDateStr();
    const hhmm = currentHHMMStr();
    const due = localState.tasks.filter(
      (t) => t.schedule?.enabled
        && t.schedule?.daily_time
        && t.schedule.last_run_date !== today
        && hhmm >= t.schedule.daily_time
        && t.target?.url?.trim()
        && (t.sources || []).some((s) => s.enabled !== false && s.url?.trim()),
    );
    if (!due.length) return;
    localState.schedulerBusy = true;
    try {
      for (const task of due) {
        await runExecute({ useLastPlan: false, trigger: 'schedule', explicitTask: cloneTask(task) });
      }
    } finally {
      localState.schedulerBusy = false;
    }
  }

  // Initial load + 30s scheduler loop
  void reloadData().catch(() => {});
  window.setInterval(() => {
    void tickDailyScheduler();
  }, 30_000);
}
