// ==UserScript==
// @name         WNACG 一键加入上次书架
// @name:zh-CN   WNACG 一键加入上次书架
// @namespace    wnacg-last-shelf
// @version      5.0.0
// @description  详情页一键加入「上一次」选的书架；详情页/书架管理页一键重建书架（删分类 → 建同名 → 自动同步新 ID，无确认）。
// @author       you
// @match        *://www.wnacg.com/*
// @match        *://wnacg.com/*
// @match        *://*.wnacg.ru/*
// @match        *://wn01.cfd/*
// @match        *://wn01.shop/*
// @match        *://wn07.ru/*
// @run-at       document-start
// @grant        GM_getValue
// @grant        GM_setValue
// @grant        GM_addStyle
// @grant        GM_addValueChangeListener
// ==/UserScript==

(function () {
  'use strict';

  /* ---------- 接口备忘（实操日志确认） ----------
   * 新增分类：POST /users-favc_save-id.html        body: favc_name={名称} → {"ret":true,…}
   * 删除分类：GET  /users-favclass_del-id-{cid}.html?ajax=true&_t=…（访问即生效）
   * 分类列表：GET  /users-users_fav.html           链接 /users-users_fav-c-{cid}.html，文字即名称
   * 加入书架：POST /users-save_fav-id-{aid}.html   body: favc_id={cid}
   * -------------------------------------------------------------- */

  const KEY = 'wnacg_last_fav_v1';
  const SITE = location.origin;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  function detectPage() {
    const href = location.href;
    const album = href.match(/photos-(?:index|slide|item)-aid-(\d+)\.html/i)
      || href.match(/aid-(\d+)\.html/i);
    if (album) return { type: 'album', aid: album[1] };
    if (/[?&]act=favclass/i.test(href) || /favclass/i.test(href)) return { type: 'favclass' };
    if (/fav/i.test(href)) {
      const shelf = href.match(/users-users_fav(?:-page-\d+)?-c-(\d+)\.html/i)
        || href.match(/[?&]c=(\d+)/);
      if (shelf) return { type: 'shelf', cid: shelf[1] };
    }
    if (/users-users_fav\.html/i.test(href)) return { type: 'favclass' };
    return { type: null };
  }
  const PAGE = detectPage();

  const getLast = () => GM_getValue(KEY, null) || null;
  const setLast = (obj) => GM_setValue(KEY, obj);

  /* 真实分类名只能来自书架列表；"#ID" 一律视为「未解析」，绝不可用于 favc_name */
  const NAMEKEY = 'wnacg_fav_names_v1';
  const isPlaceholder = (n) => !n || /^#\d+$/.test(String(n).trim());
  const displayName = (s) => (s && !isPlaceholder(s.name) ? s.name : '#' + (s ? s.id : '?'));
  const getNameMap = () => GM_getValue(NAMEKEY, {}) || {};
  function cacheNames(list) {
    const map = getNameMap();
    (list || []).forEach((s) => { if (s && s.id && !isPlaceholder(s.name)) map[String(s.id)] = String(s.name).trim(); });
    GM_setValue(NAMEKEY, map);
  }
  async function resolveName(id) {
    id = String(id);
    const cached = getNameMap()[id];
    if (!isPlaceholder(cached)) return cached;
    try {
      const list = await fetchShelves();
      cacheNames(list);
      const hit = list.find((s) => String(s.id) === id);
      return hit && !isPlaceholder(hit.name) ? String(hit.name).trim() : null;
    } catch (e) { return null; }
  }

  function remember(id, name) {
    id = String(id);
    const old = getLast();
    let resolved = !isPlaceholder(name) ? String(name).trim()
      : (old && String(old.id) === id && !isPlaceholder(old.name) ? old.name : getNameMap()[id]);
    if (isPlaceholder(resolved)) resolved = '';
    setLast({ id, name: resolved || '', ts: Date.now() });
    refreshLabel();
    return getLast();
  }

  function pickFavId(s) {
    if (!s) return null;
    s = String(s);
    let m = s.match(/favc_id["']?\s*[:=]\s*["']?(\d+)/i);
    if (m) return m[1];
    m = s.match(/save_fav[^\s"'<>]*?-c-(\d+)/i);
    return m ? m[1] : null;
  }

  /** 抓到 id 立刻记住，再异步补真实名称；补名时校验 id 没被别的操作改掉 */
  function noteFavId(id) {
    id = String(id);
    const cur = getLast();
    if (cur && String(cur.id) === id && !isPlaceholder(cur.name)) return;
    remember(id);
    resolveName(id).then((name) => {
      const now = getLast();
      if (name && now && String(now.id) === id) remember(id, name);
    });
  }

  /* ========== 1. 自动记忆「上次书架」 ========== */
  function installHook() {
    const rawOpen = XMLHttpRequest.prototype.open;
    const rawSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function () {
      this.__wnUrl = String(arguments[1] || '');
      this.__wnMethod = String(arguments[0] || 'GET').toUpperCase();
      return rawOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function (body) {
      let text = typeof body === 'string' ? body : '';
      if (!text && body && typeof body.get === 'function') text = 'favc_id=' + (body.get('favc_id') || '');
      const url = this.__wnUrl || '';
      const id = pickFavId(url + ' ' + text);
      if (id) noteFavId(id);
      // 留一份真实接口样本，便于日后校正「加入书架」等接口
      if (/save_fav|fav_save|favc_save|add_fav|favclass_|fav_del/i.test(url)) {
        GM_setValue('wnacg_api_hint_v1', { url, method: this.__wnMethod || 'GET', body: text, t: Date.now() });
      }
      return rawSend.apply(this, arguments);
    };

    const rawFetch = window.fetch;
    window.fetch = function (input, init) {
      const url = typeof input === 'string' ? input : (input && input.url) || '';
      const body = init && typeof init.body === 'string' ? init.body : '';
      const id = pickFavId(url + ' ' + body);
      if (id) noteFavId(id);
      return rawFetch.apply(this, arguments);
    };

    document.addEventListener('click', function (e) {
      const el = e.target && e.target.closest && e.target.closest('a,[onclick],button,input');
      if (!el) return;
      let attrs = [el.getAttribute('onclick'), el.getAttribute('href'), el.getAttribute('data-url'), el.value].join(' ');
      const form = el.closest && el.closest('form');
      if (form) {
        const hidden = form.querySelector('input[name="favc_id"]');
        if (hidden) attrs += ' favc_id=' + hidden.value;
      }
      const id = pickFavId(attrs);
      if (id) noteFavId(id);
    }, true);
  }

  /* ========== 2. 提示 ========== */
  function toast(msg, ok, ms) {
    let box = document.getElementById('wnqf-toast');
    if (!box) {
      box = document.createElement('div');
      box.id = 'wnqf-toast';
      document.body.appendChild(box);
    }
    box.textContent = msg;
    box.className = ok === false ? 'err' : 'ok';
    box.style.display = 'block';
    clearTimeout(box.__timer);
    box.__timer = setTimeout(() => { box.style.display = 'none'; }, ms || 3200);
  }

  /* ========== 3. 分类列表 ========== */
  async function fetchShelves() {
    const res = await fetch(SITE + '/users-users_fav.html', { credentials: 'include', cache: 'no-store' });
    if (!res.ok) throw new Error('HTTP ' + res.status);
    const html = await res.text();
    const list = shelvesFromDoc(new DOMParser().parseFromString(html, 'text/html'), html);
    cacheNames(list);
    return list;
  }

  function shelvesFromDoc(doc, html) {
    const list = [];
    doc.querySelectorAll('a[href]').forEach((a) => {
      const m = (a.getAttribute('href') || '').match(/users-users_fav(?:-page-\d+)?-c-(\d+)\.html/i);
      const name = (a.textContent || '').trim();
      if (m && m[1] !== '0' && name && !list.some((x) => x.id === m[1])) list.push({ id: m[1], name });
    });
    if (!list.length && html) {
      const re = /users-users_fav(?:-page-\d+)?-c-(\d+)\.html[^>]*>\s*([^<]{1,40}?)\s*</gi;
      let m;
      while ((m = re.exec(html)) !== null) {
        if (m[1] !== '0' && !list.some((x) => x.id === m[1])) list.push({ id: m[1], name: m[2].trim() });
      }
    }
    return list;
  }

  /* ========== 4. 一键加入上次书架 ========== */
  let busy = false, mainBtn, panel, pendingAid = null, addAfterPick = false;

  async function quickAdd(aid) {
    if (busy) return;
    const last = getLast();
    if (!last) {
      toast('先选一次书架，之后就能一键加入了', false);
      openPanel(aid, true);
      return;
    }
    busy = true;
    setMain('加入中…');
    try {
      const res = await fetch(SITE + '/users-save_fav-id-' + aid + '.html', {
        method: 'POST',
        credentials: 'include',
        headers: {
          'Content-Type': 'application/x-www-form-urlencoded; charset=UTF-8',
          'X-Requested-With': 'XMLHttpRequest',
        },
        body: new URLSearchParams({ favc_id: last.id }).toString(),
      });
      if (!res.ok) throw new Error('HTTP ' + res.status);
      const text = await res.text();
      if (/請先登入|请先登录|會員登入|登入後方可|登录后才能/.test(text)) throw new Error('登录状态已失效，请先重新登录');
      remember(last.id, last.name);
      toast('已加入「' + displayName(getLast()) + '」');
      setMain('✓ 已加入');
      setTimeout(refreshLabel, 1600);
    } catch (err) {
      toast('加入失败：' + err.message, false);
      refreshLabel();
    } finally {
      busy = false;
    }
  }

  const labelText = () => {
    const last = getLast();
    return last ? '⚡ 加入「' + displayName(last) + '」' : '⚡ 一键加入书架';
  };
  function setMain(t) { if (mainBtn) mainBtn.textContent = t; }
  function refreshLabel() {
    if (mainBtn && !busy) setMain(labelText());
    const last = getLast();
    document.querySelectorAll('.wnqf-rebuild[data-last]').forEach((b) => {
      b.__shelf = last;
      b.textContent = last ? '♻️ 重建「' + displayName(last) + '」' : '♻️ 重建书架';
      b.title = last
        ? '删除上次书架「' + displayName(last) + '」#' + last.id + ' 并新建同名分类（ID 会变，点击即执行）'
        : '请先指定一次书架';
    });
  }

  function findAnchor() {
    const thumb = document.querySelector('.uwthumb');
    const links = Array.from((thumb || document).querySelectorAll('a'));
    return { hit: links.find((a) => /加入\s*[書书]\s*架/.test((a.textContent || '').trim())), thumb };
  }

  async function openPanel(aid, autoAdd) {
    pendingAid = aid;
    addAfterPick = !!autoAdd;
    panel.style.display = 'block';
    const list = panel.querySelector('.wnqf-list');
    list.innerHTML = '<div class="wnqf-loading">读取书架分类…</div>';
    try {
      const shelves = await fetchShelves();
      if (!shelves.length) throw new Error('没读到书架分类，请确认已登录');
      const last = getLast();
      list.innerHTML = '';
      shelves.forEach((s) => {
        const item = document.createElement('div');
        item.className = 'wnqf-item' + (last && last.id === s.id ? ' cur' : '');
        item.innerHTML = '<span class="wnqf-dot"></span><span class="wnqf-name"></span><span class="wnqf-id"></span>';
        item.querySelector('.wnqf-name').textContent = s.name;
        item.querySelector('.wnqf-id').textContent = '#' + s.id + (last && last.id === s.id ? ' · 当前' : '');
        item.onclick = () => {
          remember(s.id, s.name);
          panel.style.display = 'none';
          toast('已设为上次书架「' + s.name + '」');
          if (addAfterPick && pendingAid) quickAdd(pendingAid);
        };
        list.appendChild(item);
      });
      const cur = getLast();
      if (cur && isPlaceholder(cur.name)) {
        const matched = shelves.find((s) => s.id === cur.id);
        if (matched) remember(cur.id, matched.name);
      }
    } catch (err) {
      list.innerHTML = '<div class="wnqf-loading">' + err.message + '</div>';
    }
  }

  function buildUI(aid) {
    const { hit, thumb } = findAnchor();
    const wrap = document.createElement('span');
    wrap.id = 'wnqf-wrap';
    wrap.innerHTML =
      '<button id="wnqf-main" type="button"></button>' +
      '<button id="wnqf-pick" type="button" title="更换 / 指定书架">▾</button>' +
      '<div id="wnqf-panel">' +
        '<div class="wnqf-hd">选择书架 <span id="wnqf-close">×</span></div>' +
        '<div class="wnqf-tip">选中即记为「上次书架」；之后主按钮一键加入。</div>' +
        '<div class="wnqf-list"></div>' +
      '</div>';
    wrap.appendChild(rebuildBtn(getLast(), ''));
    wrap.querySelector('.wnqf-rebuild').setAttribute('data-last', '1');

    if (hit) hit.insertAdjacentElement('afterend', wrap);
    else if (thumb) thumb.appendChild(wrap);
    else { wrap.classList.add('wnqf-float'); document.body.appendChild(wrap); }

    mainBtn = wrap.querySelector('#wnqf-main');
    panel = wrap.querySelector('#wnqf-panel');
    setMain(labelText());
    refreshLabel();
    mainBtn.title = '快捷键 Alt + S';
    mainBtn.onclick = () => quickAdd(aid);
    wrap.querySelector('#wnqf-pick').onclick = (e) => {
      e.stopPropagation();
      if (panel.style.display === 'block') panel.style.display = 'none';
      else openPanel(aid, false);
    };
    wrap.querySelector('#wnqf-close').onclick = () => { panel.style.display = 'none'; };
    document.addEventListener('click', (e) => {
      if (!wrap.contains(e.target)) panel.style.display = 'none';
    });
    document.addEventListener('keydown', (e) => {
      if (e.altKey && (e.key === 's' || e.key === 'S')) { e.preventDefault(); quickAdd(aid); }
    });
  }

  /* ========== 5. 重建书架：删分类 → 建同名 → 换 ID（无确认） ========== */
  const API = {
    delClass: (id) => SITE + '/users-favclass_del-id-' + id + '.html',
    saveClass: SITE + '/users-favc_save-id.html',
  };
  const ajaxUrl = (u) => u + (u.includes('?') ? '&' : '?') + 'ajax=true&_t=' + Math.random();
  const AUTO_RELOAD = true;   // 管理页/书架页重建后刷新，让站方 DOM 里的旧 ID 一起换掉
  const MSGKEY = 'wnqf_flash_v1';

  async function req(url, opts) {
    opts = opts || {};
    const res = await fetch(url, {
      method: opts.method || 'GET',
      credentials: 'include',
      cache: 'no-store',
      headers: Object.assign(
        { 'X-Requested-With': 'XMLHttpRequest' },
        opts.body ? { 'Content-Type': 'application/x-www-form-urlencoded; charset=UTF-8' } : {}
      ),
      body: opts.body ? opts.body.toString() : undefined,
    });
    if (!res.ok) throw new Error('HTTP ' + res.status);
    const text = await res.text();
    if (/請先登入|请先登录|會員登入/.test(text)) throw new Error('登录状态已失效，请重新登录');
    return text;
  }

  /** 把页面上所有指向旧 ID 的按钮（含管理页 chip 的显示文本）换成新 ID */
  function syncButtons(oldId, fresh) {
    document.querySelectorAll('.wnqf-rebuild').forEach((b) => {
      const s = b.__shelf;
      if (!s || String(s.id) !== String(oldId)) return;
      b.__shelf = { id: fresh.id, name: fresh.name };
      b.title = '删除分类「' + fresh.name + '」#' + fresh.id + ' 并新建同名（ID 会变，点击即执行）';
      const chip = b.closest && b.closest('.wnqf-chip');
      if (chip) {
        const tn = Array.from(chip.childNodes).find((n) => n.nodeType === 3);
        if (tn) tn.nodeValue = fresh.name + ' #' + fresh.id;
      }
    });
  }

  let rebuilding = false;
  function setRebuildBtns(on) {
    document.querySelectorAll('.wnqf-rebuild').forEach((b) => {
      b.disabled = on;
      if (on) { b.dataset.txt = b.textContent; b.textContent = '重建中…'; }
      else if (b.dataset.txt) { b.textContent = b.dataset.txt; delete b.dataset.txt; }
    });
  }

  async function rebuild(shelf) {
    if (rebuilding || !shelf) return;
    const oldId = String(shelf.id);
    // 名称必须是真实分类名；占位 "#ID" 先去列表查，查不到就拒绝执行
    let name = shelf.name;
    if (isPlaceholder(name)) name = await resolveName(oldId);
    if (isPlaceholder(name)) {
      toast('没读到 #' + oldId + ' 的书架名称，已停止（不会拿 #ID 当名称新建）', false, 6000);
      return;
    }
    name = String(name).trim();
    rebuilding = true;
    setRebuildBtns(true);
    try {
      const before = await fetchShelves();
      const beforeIds = new Set(before.map((s) => String(s.id)));

      const delText = await req(ajaxUrl(API.delClass(oldId)));
      if (/失敗|失败|\berror\b|不存在|權限|权限/i.test(delText)) throw new Error('删除分类失败');

      const saveText = await req(API.saveClass, {
        method: 'POST', body: new URLSearchParams({ favc_name: name }),
      });
      if (!/"ret"\s*:\s*true|保存收藏分類成功|保存书架分类成功/i.test(saveText)) {
        throw new Error('新建分类失败；旧分类 #' + oldId + ' 已删除，请手动新建「' + name + '」');
      }

      // 接口不返回新 id，靠分类列表差集拿；站方可能有缓存，多试几次
      let fresh = null, list = [];
      for (let i = 0; i < 10 && !fresh; i++) {
        list = await fetchShelves();
        fresh = list.find((s) => !beforeIds.has(String(s.id)) && String(s.name || '').trim() === name) || null;
        if (!fresh) await sleep(400);
      }
      if (!fresh) {
        const newer = list.filter((s) => !beforeIds.has(String(s.id)));
        if (newer.length === 1) fresh = newer[0];   // 名称编码不一致时兜底
      }
      if (!fresh) {
        toast('已删除旧分类 #' + oldId + '，但没读到新 ID；请手动新建「' + name + '」后从 ▾ 重新指定书架', false, 7000);
        return;
      }

      const freshName = isPlaceholder(fresh.name) ? name : String(fresh.name).trim();
      const freshShelf = { id: String(fresh.id), name: freshName };
      cacheNames([freshShelf]);

      // 同步 GM（上次书架）、本页所有按钮、名称映射表
      const last = getLast();
      if (last && String(last.id) === oldId) remember(freshShelf.id, freshName);
      syncButtons(oldId, freshShelf);

      const msg = '已重建「' + freshName + '」· #' + oldId + ' → #' + freshShelf.id + '（上次书架已同步）';
      if (PAGE.type === 'album' || !AUTO_RELOAD) {
        toast(msg, true, 5000);   // 详情页按钮由脚本渲染，已按新 GM 同步，无需刷新
      } else {
        try { sessionStorage.setItem(MSGKEY, msg); } catch (e) {}
        toast(msg, true, 700);
        setTimeout(() => {
          if (PAGE.type === 'shelf') location.href = SITE + '/users-users_fav-c-' + freshShelf.id + '.html';
          else location.reload();
        }, 750);
      }
    } catch (err) {
      toast('重建失败：' + err.message, false, 5500);
    } finally {
      rebuilding = false;
      setRebuildBtns(false);
      refreshLabel();
    }
  }

  function rebuildBtn(shelf, label) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'wnqf-rebuild' + (/^test$/i.test(shelf && shelf.name) ? ' wnqf-test' : '');
    btn.textContent = label === '' ? '' : (label || '♻️ 重建');
    btn.__shelf = shelf;
    btn.title = shelf
      ? '删除分类「' + (isPlaceholder(shelf.name) ? '（点击时读取名称）' : shelf.name) + '」#' + shelf.id +
        ' 并新建同名（ID 会变，点击即执行）'
      : '请先指定一次书架';
    btn.onclick = (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (btn.hasAttribute('data-last') && !getLast()) {
        toast('先选一次书架', false);
        if (PAGE.type === 'album' && panel) openPanel(PAGE.aid, false);
        return;
      }
      rebuild(btn.__shelf || getLast());
    };
    return btn;
  }

  /** 书架管理页：每个分类一个按钮 */
  function buildClassUI() {
    if (document.getElementById('wnqf-classbar')) return;
    const shelves = shelvesFromDoc(document, '');
    cacheNames(shelves);
    const bar = document.createElement('div');
    bar.id = 'wnqf-classbar';
    bar.className = 'wnqf-bar';
    bar.innerHTML = '<span class="wnqf-bartitle">书架助手</span><span class="wnqf-barhint">点击即重建，不弹确认</span>';

    const addChips = (list) => {
      list.forEach((s) => {
        const chip = document.createElement('span');
        chip.className = 'wnqf-chip';
        chip.appendChild(document.createTextNode((isPlaceholder(s.name) ? '（名称待读取）' : s.name) + ' #' + s.id));
        chip.appendChild(rebuildBtn(s, /^test$/i.test(s.name) ? '♻️ 重建 test' : '♻️ 重建'));
        bar.appendChild(chip);
      });
    };

    if (!shelves.length) {
      bar.innerHTML += '<span class="wnqf-barhint wnqf-hint2">正在从书架页读取分类…</span>';
      document.body.appendChild(bar);
      fetchShelves().then((list) => {
        const hint = bar.querySelector('.wnqf-hint2');
        if (hint) hint.remove();
        if (!list.length) { bar.innerHTML += '<span class="wnqf-barhint">没读到分类，请确认已登录</span>'; return; }
        addChips(list);
      }).catch((e) => {
        const hint = bar.querySelector('.wnqf-hint2');
        if (hint) hint.textContent = '读取分类失败：' + e.message;
      });
      return;
    }

    shelves.forEach((s) => {
      const link = Array.from(document.querySelectorAll('a[href]')).find((a) => {
        const h = a.getAttribute('href') || '';
        return h.includes('users-users_fav') && h.includes('-c-' + s.id + '.html');
      });
      if (link) link.insertAdjacentElement('afterend', rebuildBtn(s, '♻️ 重建'));
    });
    document.body.appendChild(bar);
  }

  /** 具体书架页：顶部一个按钮 */
  function buildShelfUI() {
    if (document.getElementById('wnqf-shelfbar')) return;
    const cid = String(PAGE.cid);
    let name = getNameMap()[cid] || '';   // 绝不能用 "#ID" 当名称
    const hit = Array.from(document.querySelectorAll('a[href]')).find((a) => {
      const h = (a.getAttribute('href') || '').toLowerCase();
      return h.includes('users-users_fav') && h.includes('-c-' + cid + '.html');
    });
    if (hit && (hit.textContent || '').trim() && !isPlaceholder(hit.textContent.trim()))
      name = hit.textContent.trim();
    if (isPlaceholder(name)) {
      resolveName(cid).then((n) => {
        if (!n) return;
        const b = document.querySelector('#wnqf-shelfbar .wnqf-rebuild');
        if (b) { b.__shelf = { id: cid, name: n }; b.title = '删除分类「' + n + '」#' + cid + ' 并新建同名（ID 会变，点击即执行）'; }
      });
    }
    const bar = document.createElement('div');
    bar.id = 'wnqf-shelfbar';
    bar.className = 'wnqf-bar';
    const title = document.createElement('span');
    title.className = 'wnqf-bartitle';
    title.textContent = '书架助手 · ' + (isPlaceholder(name) ? '#' + cid : name);
    bar.appendChild(title);
    bar.appendChild(rebuildBtn({ id: cid, name }, '♻️ 重建此书架'));
    document.body.appendChild(bar);
  }

  /* ========== 6. 样式 ========== */
  const CSS = `
    #wnqf-wrap{position:relative;display:inline-flex;vertical-align:middle;margin-left:8px;
      font-size:14px;font-family:inherit;line-height:1.4;z-index:99998}
    #wnqf-main,#wnqf-pick{border:0;cursor:pointer;color:#fff;background:#4a90e2;
      padding:6px 12px;font-size:13px;font-family:inherit;white-space:nowrap}
    #wnqf-main{border-radius:4px 0 0 4px;max-width:230px;overflow:hidden;text-overflow:ellipsis}
    #wnqf-pick{border-radius:0;border-left:1px solid rgba(255,255,255,.35);padding:6px 9px}
    #wnqf-main:hover,#wnqf-pick:hover{background:#357abd}
    #wnqf-wrap.wnqf-float{position:fixed;right:18px;bottom:18px;margin:0;
      box-shadow:0 4px 18px rgba(0,0,0,.35);border-radius:4px}
    #wnqf-panel{display:none;position:absolute;top:calc(100% + 6px);right:0;width:260px;
      max-height:340px;overflow:auto;background:#fff;color:#333;border:1px solid #d8dde5;
      border-radius:6px;box-shadow:0 8px 28px rgba(0,0,0,.28);font-size:13px;text-align:left}
    #wnqf-wrap.wnqf-float #wnqf-panel{top:auto;bottom:calc(100% + 8px)}
    .wnqf-hd{padding:10px 12px 6px;font-weight:600;display:flex;justify-content:space-between}
    #wnqf-close{cursor:pointer;color:#999;font-size:18px;line-height:1}
    #wnqf-close:hover{color:#333}
    .wnqf-tip{padding:0 12px 8px;color:#888;font-size:12px;border-bottom:1px solid #eee}
    .wnqf-list{padding:4px 0}
    .wnqf-item{display:flex;align-items:center;gap:8px;padding:8px 12px;cursor:pointer}
    .wnqf-item:hover{background:#eef5fd}
    .wnqf-item.cur{background:#f0f7ff}
    .wnqf-dot{width:7px;height:7px;border-radius:50%;background:#c9d3df;flex:none}
    .wnqf-item.cur .wnqf-dot{background:#4a90e2}
    .wnqf-name{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
    .wnqf-id{color:#aaa;font-size:11px;flex:none}
    .wnqf-loading{padding:14px 12px;color:#888}
    #wnqf-toast{display:none;position:fixed;top:18px;left:50%;transform:translateX(-50%);
      padding:10px 18px;border-radius:5px;color:#fff;font-size:14px;z-index:100001;
      box-shadow:0 4px 16px rgba(0,0,0,.25);font-family:inherit;max-width:80vw}
    #wnqf-toast.ok{background:#32383f}
    #wnqf-toast.err{background:#c0392b}
    .wnqf-bar{position:relative;z-index:99990;display:flex;flex-wrap:wrap;align-items:center;gap:8px;
      margin:10px 0;padding:10px 12px;background:#fff;color:#333;border:1px solid #d8dde5;
      border-radius:6px;font-size:13px;font-family:inherit;box-shadow:0 2px 10px rgba(0,0,0,.08)}
    .wnqf-bartitle{font-weight:600;color:#4a90e2}
    .wnqf-barhint{color:#888;font-size:12px}
    .wnqf-chip{display:inline-flex;align-items:center;gap:6px;padding:3px 8px;
      background:#f5f8fc;border:1px solid #e1e8f0;border-radius:4px}
    .wnqf-rebuild{border:1px solid #e0a3a3;background:#fff;color:#c0392b;cursor:pointer;
      padding:4px 10px;border-radius:4px;font-size:12px;font-family:inherit;white-space:nowrap}
    .wnqf-rebuild:hover{background:#c0392b;color:#fff;border-color:#c0392b}
    .wnqf-rebuild:disabled{opacity:.55;cursor:not-allowed}
    .wnqf-rebuild.wnqf-test{border-color:#4a90e2;color:#4a90e2}
    .wnqf-rebuild.wnqf-test:hover{background:#4a90e2;color:#fff}
    #wnqf-wrap .wnqf-rebuild{border-radius:0 4px 4px 0;border-left:0;padding:6px 10px;
      font-size:12px;max-width:170px;overflow:hidden;text-overflow:ellipsis}
    #wnqf-wrap .wnqf-rebuild:hover{background:#c0392b;color:#fff;border-color:#c0392b}
  `;

  /* ========== 7. 启动 ========== */
  let cssDone = false, flashDone = false;
  function init() {
    if (!PAGE.type) return;
    if (!cssDone) { GM_addStyle(CSS); cssDone = true; }
    if (!document.body) return;
    if (!flashDone) {   // 重建后刷新，把结果消息带过来再显示一次
      flashDone = true;
      try {
        const flash = sessionStorage.getItem(MSGKEY);
        if (flash) { sessionStorage.removeItem(MSGKEY); toast(flash, true, 5000); }
      } catch (e) {}
    }
    if (PAGE.type === 'album' && !document.getElementById('wnqf-wrap')) buildUI(PAGE.aid);
    else if (PAGE.type === 'favclass') buildClassUI();
    else if (PAGE.type === 'shelf') buildShelfUI();
  }

  if (PAGE.type) {
    installHook();
    // 旧版本可能把 "#ID" 存成了名称，启动时补回真实分类名
    const last = getLast();
    if (last && isPlaceholder(last.name)) {
      resolveName(last.id).then((n) => {
        const now = getLast();
        if (n && now && String(now.id) === String(last.id)) remember(now.id, n);
      });
    }
    // 其他标签页重建后，本页「上次书架」按钮跟着换 ID
    if (typeof GM_addValueChangeListener === 'function') {
      GM_addValueChangeListener(KEY, (name, oldV, newV, remote) => {
        if (!remote) return;
        refreshLabel();
        if (PAGE.type !== 'album' && oldV && newV &&
            String(oldV.id) !== String(newV.id) && document.body) {
          toast('书架已在其他标签页重建，刷新页面以同步新 ID', true, 4500);
        }
      });
    }
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();

  let tries = 0;
  const timer = setInterval(() => {
    if (++tries > 20) return clearInterval(timer);
    init();
  }, 300);
})();
