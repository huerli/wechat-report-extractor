export function initTencentConnection(root, invoke, onState = () => {}, standalone = false) {
  root.innerHTML = `
    <div class="tdoc-head">
      <label class="tdoc-route">
        <span>腾讯文档连接</span>
        <select id="syncTencentMode" class="push-online-select" aria-label="当前任务的腾讯文档连接方式">
          <option value="auto">自动（OpenAPI / 网页）</option>
          <option value="mcp">腾讯文档 MCP</option>
        </select>
      </label>
      <span class="tdoc-badge"></span>
      <button type="button" class="btn btn-ghost btn-sm" data-action="expand" aria-controls="tdocPanel">管理连接</button>
    </div>
    <div id="tdocPanel" class="tdoc-panel" hidden>
      <p class="tdoc-note">在腾讯文档官网核对账号和权限。多表同步与本机聊天连接器共用此授权。</p>
      <p class="tdoc-note tdoc-scope">连接方式仅影响腾讯文档普通电子表格。MCP 写入异常时会停止，不会换用其他通道重写。</p>
      <p class="tdoc-note tdoc-storage"></p>
      <div class="tdoc-actions">
        <button type="button" class="btn btn-primary btn-sm" data-action="start">前往腾讯授权</button>
        <button type="button" class="btn btn-primary btn-sm" data-action="finish">我已授权</button>
        <button type="button" class="btn btn-secondary btn-sm" data-action="cancel">取消授权流程</button>
        <button type="button" class="btn btn-secondary btn-sm" data-action="check">验证连接</button>
        <button type="button" class="btn btn-ghost btn-sm sync-del-btn" data-action="forget">移除本机授权</button>
      </div>
      <p class="tdoc-message" role="status" aria-live="polite"></p>
      <details class="tdoc-manual">
        <summary>改用个人 MCP Token</summary>
        <div class="tdoc-actions">
          <input id="tdocToken" type="password" aria-label="腾讯文档个人 MCP Token" placeholder="粘贴 Token，仅用于本机验证和保存" maxlength="8192" autocomplete="off" spellcheck="false" />
          <button type="button" class="btn btn-secondary btn-sm" data-action="save">验证并保存</button>
        </div>
      </details>
    </div>`;
  const find = s => root.querySelector(s);
  const button = name => find('[data-action="' + name + '"]');
  const panel = find('#tdocPanel');
  const mode = find('#syncTencentMode');
  const token = find('#tdocToken');
  const badge = find('.tdoc-badge');
  const manual = find('details');
  const message = find('.tdoc-message');
  let current = { source: 'none', configured: false };
  let pending = false;
  let verification = '';
  let busy = false;
  let expanded = standalone;

  function note(text, error = false) {
    message.textContent = text;
    message.classList.toggle('tdoc-error', error);
  }

  function render() {
    const env = current.source === 'env';
    const active = current.configured;
    const waiting = current.pending;
    const state = waiting ? '等待授权' : verification || (active ? '已配置' : '未授权');
    badge.textContent = 'MCP · ' + state + (env ? '（环境变量）' : '');
    badge.classList.toggle('tdoc-verified', verification === '已验证' && !waiting);
    find('.tdoc-route').hidden = standalone;
    find('.tdoc-scope').hidden = standalone;
    button('expand').hidden = standalone;
    button('expand').textContent = expanded ? '收起' : '管理连接';
    button('expand').setAttribute('aria-expanded', String(expanded));
    panel.hidden = !expanded;
    button('start').hidden = env || waiting;
    button('start').textContent = active ? '重新授权' : '前往腾讯授权';
    button('finish').hidden = !waiting;
    button('cancel').hidden = !waiting;
    button('check').hidden = waiting || !active;
    button('forget').hidden = env || waiting || !active;
    manual.hidden = env || waiting;
    find('.tdoc-storage').textContent = env
      ? '由 TENCENT_DOCS_TOKEN 提供授权。要切换账号，请先移除环境变量。'
      : current.storage === 'dpapi' ? '授权由 Windows 在当前用户下加密保存。'
        : '授权保存在仅当前用户可读写的本机文件中。';
    for (const el of root.querySelectorAll('button, input, select')) el.disabled = busy;
    onState({ busy, blocked: mode.value === 'mcp' && !active, changed: pending });
    pending = false;
  }

  function clearSecret() {
    token.value = '';
    manual.open = false;
  }

  async function run(action) {
    if (busy) return;
    if (action === 'expand') {
      expanded = !expanded;
      if (!expanded) clearSecret();
      render();
      if (expanded) await run('status');
      return;
    }
    if (action === 'forget' && !window.confirm('移除本机保存的腾讯文档授权？共用它的聊天工具和 MCP 同步任务需要重新授权。腾讯官网的授权不会被撤销。')) return;
    const value = action === 'save' ? token.value.trim() : null;
    if (action === 'save' && !value) {
      note('请先填写个人 MCP Token。', true);
      token.focus();
      return;
    }
    if (action !== 'status') clearSecret();
    busy = true;
    if (action !== 'status') note('正在处理腾讯文档连接…');
    render();
    try {
      const result = await invoke('wre_tencent_mcp', { action, token: value });
      if (current.configured !== result.configured || current.source !== result.source) verification = '';
      current = result;
      pending = ['save', 'finish', 'forget'].includes(action);
      if (result.capabilities) {
        const c = result.capabilities;
        verification = c.notice ? '部分服务已连接' : '已验证';
        const summary = c.notice
          ? (c.docs ? '通用文档服务已连接，发现 ' + c.docs + ' 个工具。' : '电子表格服务已连接，发现 ' + c.sheet + ' 个工具。')
          : '连接成功，已发现 ' + c.docs + ' 个文档工具、' + c.sheet + ' 个表格工具。';
        const tip = c.read
          ? (c.write ? '已识别普通表格读取和批量写入工具，权限以具体文档为准。' : '已识别普通表格读取工具，未发现批量写入工具。')
          : '本次未识别到完整的普通表格读取工具。可用的聊天工具仍可使用，多表同步可选择「自动（OpenAPI / 网页）」。';
        note(summary + tip + (c.notice ? c.notice + '。可稍后点「验证连接」复查。' : ''));
      } else if (current.pending) {
        note('请在 5 分钟内完成官网授权，然后点击「我已授权」。');
      } else if (action === 'forget') {
        verification = '';
        note('已移除本机授权。');
      } else if (action === 'cancel') {
        note('已取消本次授权流程。');
      } else if (!current.configured) {
        note('尚未授权。可选择「前往腾讯授权」，无需把 Token 发到聊天中。');
      } else {
        note('点击「验证连接」可检查腾讯文档服务，无需读取文档内容。');
      }
    } catch (err) {
      verification = '';
      note(String(err), true);
    } finally {
      busy = false;
      render();
    }
  }

  root.addEventListener('click', e => {
    const name = e.target.closest('button')?.dataset.action;
    if (name) void run(name);
  });
  root.addEventListener('keydown', e => {
    if (e.key === 'Enter' && e.target === token) {
      e.preventDefault();
      void run('save');
    } else if (e.key === 'Escape' && (manual.open || (!standalone && expanded))) {
      e.preventDefault();
      e.stopPropagation();
      if (manual.open) clearSecret();
      else expanded = false;
      render();
    }
  });
  manual.addEventListener('toggle', () => { if (!manual.open) token.value = ''; });
  mode.addEventListener('change', () => {
    expanded = mode.value === 'mcp' && !current.configured;
    clearSecret();
    render();
  });
  return {
    get enabled() { return mode.value === 'mcp'; },
    refresh: () => run('status'),
    select(enabled) {
      mode.value = enabled ? 'mcp' : 'auto';
      expanded = standalone || (enabled && !current.configured);
      clearSecret();
      render();
    },
    clearSecret,
  };
}

const standalone = document.getElementById('tdocStandalone');
if (standalone) {
  const connection = initTencentConnection(standalone, window.__TAURI__.core.invoke, undefined, true);
  connection.select(true);
  void connection.refresh();
}
