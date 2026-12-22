import { clipboard, type NativeImage, type WebContents } from 'electron';
import type { ConversationMessage, HandoffContextResult } from '../src/types';

function buildExtractLastReplyScript(maxLength: number): string {
  return `(() => {
    const MAX_LEN = ${Math.max(200, Math.floor(maxLength))};
    const SKIP_RE = /^(聊天|通话|邀请|旁聊|新旁聊|主聊天|消息|搜索|分享我的新形象|我换新形象啦|已连接|未连接|连接中|选项\\d+|\\d{1,2}:\\d{2})$/i;
    const CLEAN = (s) => (s || '').replace(/\\s+/g, ' ').trim();
    // Side-chat panel header chip: display name plus presence word ("wendy", "wendy\\n空闲中",
    // measured live 2026-12-19: 112x98 chip at 296,12 inside the 560-wide panel, plus an
    // opacity-0 duplicate column). It is not an assistant reply, but when the bubbles are
    // hidden (new side chat opened) Tier 2 used to pick it as the reply; the chip sits in the
    // panel's pointer-events-none top overlay while real bubbles (checked on muse-B) have no
    // such ancestor.
    const HEADER_CHIP_RE = /^(?:[^\\n]{1,40}\\n)?(空闲中|在线|离线|输入中|正在输入|思考中|正在预热)$/;

    const isVisible = (el) => {
      if (!el) return false;
      const st = window.getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
        return false;
      }
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };

    const isFilteredBubbleText = (text) => {
      if (!text || text.length < 1) return true;
      if (SKIP_RE.test(CLEAN(text))) return true;
      if (
        text.startsWith('[以下为双 Muse 趣味互动剧场') ||
        text.startsWith('【来自 ') ||
        text.startsWith('[Dual-Muse Theater') ||
        text.startsWith('[From ')
      )
        return true;
      if (text.includes('我换新形象啦') && text.includes('分享我的新形象')) return true;
      return false;
    };

    const formatOut = (chosen) =>
      chosen.length > MAX_LEN ? chosen.slice(0, MAX_LEN) + '…' : chosen;

    // P8.15: tag the element the extractor read with a per-call sequence number, so the desktop
    // poll loop can tell by element identity (not text) whether the reply came from a bubble that
    // existed before the prompt was sent. Side-effect only; the returned text is unchanged.
    const markPick = (el) => {
      try {
        const seq = (window.__musePick = (window.__musePick || 0) + 1);
        el.setAttribute('data-muse-pick', String(seq));
      } catch (e) {}
      return el;
    };

    // muse.ai renders a fenced code block to a hatch-md-code wrapper (header language label +
    // <pre> with display:block .chl-line spans); innerText drops the fence and doubles the line
    // breaks. Rebuild the fence from the <pre> textContent (single newlines), replacing the
    // pre's innerText region plus its header label line. While the reply is still streaming the
    // text is left alone (a half-written body must not be closed into a "complete" fence).
    const withFences = (el, text) => {
      if (!el || !text) return text;
      if (
        el.getAttribute('aria-busy') === 'true' ||
        el.closest('[aria-busy="true"]') ||
        el.querySelector('[data-hatch-markdown-streaming="true"]')
      ) {
        return text;
      }
      let cursor = 0;
      for (const pre of el.querySelectorAll('pre')) {
        const code = pre.querySelector('code');
        const body = ((code ? code.textContent : pre.textContent) || '').replace(/\\n+$/, '');
        if (!body.trim()) continue;
        const block = pre.closest('[data-hatch-code-block], .hatch-md-code');
        let lang = '';
        if (block) {
          const head = block.querySelector('.hatch-md-code-header');
          if (head) {
            let label = '';
            for (const ch of head.children) {
              if (ch.tagName === 'BUTTON') continue;
              if (ch.tagName === 'SPAN' && (ch.textContent || '').trim()) {
                label = ch.textContent;
                break;
              }
            }
            if (!label) label = head.textContent || '';
            lang = label.trim().split(/\\s+/)[0] || '';
          }
        }
        if (!lang && code) {
          const lm = /(?:^|\\s)language-([A-Za-z0-9_+#.-]+)/.exec(String(code.className || ''));
          if (lm) lang = lm[1];
        }
        lang = lang.replace(/[^A-Za-z0-9_+#.-]/g, '').toLowerCase();
        if (!lang) {
          const lines = body.split('\\n');
          const diffLike =
            lines.some((ln) => ln.startsWith('--- ') || ln.startsWith('diff --git ') || ln.startsWith('@@ ')) &&
            lines.some((ln) => ln.startsWith('+++ '));
          if (diffLike) lang = 'diff';
        }
        const findAt = (ndl) => {
          let from = cursor;
          while (from <= text.length) {
            const i = text.indexOf(ndl, from);
            if (i < 0) return -1;
            const end = i + ndl.length;
            const beforeOk = i === 0 || text[i - 1] === '\\n';
            const afterOk = end >= text.length || text[end] === '\\n';
            if (beforeOk && afterOk) return i;
            from = i + 1;
          }
          return -1;
        };
        const rawNeedle = (pre.innerText || '').replace(/\\n+$/, '');
        if (!rawNeedle.trim()) continue;
        let needle = rawNeedle;
        let origAt = findAt(needle);
        if (origAt < 0) {
          needle = rawNeedle.trim();
          origAt = findAt(needle);
        }
        if (origAt < 0) continue;
        let at = origAt;
        if (lang) {
          const before = text.slice(0, origAt);
          if (before.endsWith('\\n')) {
            const end = before.length - 1;
            const start = before.lastIndexOf('\\n', end - 1) + 1;
            if (before.slice(start, end).trim().toLowerCase() === lang) at = start;
          }
        }
        const fenced = '\`\`\`' + lang + '\\n' + body + '\\n\`\`\`';
        text = text.slice(0, at) + fenced + text.slice(origAt + needle.length);
        cursor = at + fenced.length;
      }
      return text;
    };

    // Tier 1: Exact muse.ai assistant bubble class
    const exactBubbles = Array.from(
      document.querySelectorAll('[class*="hatch-agent-bubble-bg"]')
    );
    const tier1 = [];
    for (let idx = 0; idx < exactBubbles.length; idx++) {
      const el = exactBubbles[idx];
      if (!el || el.tagName === 'BUTTON') continue;
      if (!isVisible(el)) continue;
      if (el.querySelector('textarea, input')) continue;
      const r = el.getBoundingClientRect();
      if (r.width < 12 || r.height < 12) continue;
      const text = (el.innerText || '').trim();
      if (isFilteredBubbleText(text)) continue;
      tier1.push({ el, text, bottom: r.bottom, idx });
    }
    if (tier1.length > 0) {
      const inView = tier1.filter((item) => item.bottom > 60 && item.bottom <= window.innerHeight + 80);
      if (inView.length > 0) {
        inView.sort((a, b) => b.bottom - a.bottom || b.idx - a.idx);
        return formatOut(withFences(markPick(inView[0].el), inView[0].text));
      }
      return formatOut(withFences(markPick(tier1[tier1.length - 1].el), tier1[tier1.length - 1].text));
    }

    // Tier 2: Fallback heuristic bounded by composer column
    const hasVisibleBg = (el) => {
      const bg = window.getComputedStyle(el).backgroundColor;
      return Boolean(bg && bg !== 'rgba(0, 0, 0, 0)' && bg !== 'transparent');
    };

    let composerTop = window.innerHeight - 70;
    let colLeft = 0;
    let colRight = window.innerWidth;

    const composerCandidates = Array.from(
      document.querySelectorAll('textarea, [contenteditable="true"], input')
    )
      .filter((el) => {
        if (!isVisible(el)) return false;
        const r = el.getBoundingClientRect();
        return r.top >= window.innerHeight * 0.45 && r.width > 40;
      })
      .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);

    const composerEl = composerCandidates[0];
    if (composerEl) {
      let box = composerEl;
      let boxRect = box.getBoundingClientRect();
      let cur = composerEl.parentElement;
      for (let i = 0; i < 4 && cur && cur !== document.body; i++) {
        const cr = cur.getBoundingClientRect();
        const st = window.getComputedStyle(cur);
        const radius = parseFloat(st.borderRadius) || 0;
        if (
          cr.width >= boxRect.width &&
          cr.width <= window.innerWidth &&
          cr.top >= window.innerHeight * 0.45 &&
          (radius > 0 || hasVisibleBg(cur))
        ) {
          box = cur;
          boxRect = cr;
        }
        cur = cur.parentElement;
      }
      composerTop = Math.min(composerTop, boxRect.top - 10);
      colLeft = Math.max(0, boxRect.left);
      colRight = Math.min(window.innerWidth, boxRect.right);
    }

    const colWidth = Math.max(120, colRight - colLeft);

    const isRightAlignedBubble = (r) => {
      const distLeft = Math.max(0, r.left - colLeft);
      const distRight = Math.max(0, colRight - r.right);
      return distRight < distLeft - 12 && r.left > colLeft + colWidth * 0.14;
    };

    const candidates = [];
    const blocks = document.querySelectorAll('div, article, section, p');
    for (const el of blocks) {
      if (!isVisible(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.bottom <= 60 || r.top >= composerTop) continue;
      if (r.left < colLeft - 14 || r.right > colRight + 14) continue;
      if (r.width < 20 || r.width > colWidth * 0.96) continue;
      if (r.height < 20 || r.height > window.innerHeight * 0.85) continue;

      if (isRightAlignedBubble(r)) continue;

      const text = (el.innerText || '').trim();
      if (isFilteredBubbleText(text) || text.length > 4000) continue;
      // The side-chat panel header shows the participant chip ("wendy", "wendy\\n空闲中") in a
      // pointer-events-none top overlay; both checks stay scoped to such an ancestor so a real
      // reply that is a bare status word / a short single line elsewhere is still taken.
      if (
        el.closest('[class*="pointer-events-none"]') &&
        (HEADER_CHIP_RE.test(text) || (text.length <= 24 && !text.includes('\\n')))
      ) {
        continue;
      }
      if (el.querySelector('textarea, input')) continue;

      const descendants = el.querySelectorAll('div, article, section, p');
      let containsUserBubble = false;
      let wrapsSingleColoredBubble = false;
      const area = r.width * r.height;

      for (const c of descendants) {
        if (!isVisible(c) || !hasVisibleBg(c)) continue;
        const cr = c.getBoundingClientRect();
        if (cr.width >= 20 && isRightAlignedBubble(cr)) {
          containsUserBubble = true;
          break;
        }
        const ct = (c.innerText || '').trim();
        if (
          ct.length >= Math.max(1, text.length * 0.88) &&
          cr.width * cr.height < area * 0.96
        ) {
          wrapsSingleColoredBubble = true;
        }
      }
      if (containsUserBubble || wrapsSingleColoredBubble) continue;

      candidates.push({
        el,
        text,
        bottom: r.bottom,
        hasBubbleBg: hasVisibleBg(el),
      });
    }

    if (candidates.length === 0) return null;
    candidates.sort((a, b) => {
      if (Math.abs(b.bottom - a.bottom) > 20) {
        return b.bottom - a.bottom;
      }
      if (b.hasBubbleBg !== a.hasBubbleBg) {
        return (b.hasBubbleBg ? 1 : 0) - (a.hasBubbleBg ? 1 : 0);
      }
      return b.text.length - a.text.length;
    });

    return formatOut(withFences(markPick(candidates[0].el), candidates[0].text));
  })()`;
}

const FOCUS_COMPOSER_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden') return false;
    const r = el.getBoundingClientRect();
    return r.width > 40 && r.height > 16;
  };
  const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
  if (exact && isVisible(exact)) {
    exact.focus();
    exact.click();
    return true;
  }
  const list = Array.from(
    document.querySelectorAll(
      'textarea, [contenteditable="true"], input[type="text"], input:not([type])'
    )
  );
  const visible = list
    .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
    .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
  const target = visible[0];
  if (!target) return false;
  target.focus();
  target.click();
  return true;
})()`;

const FALLBACK_CLICK_SEND_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };

  const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
  const list = Array.from(
    document.querySelectorAll(
      'textarea, [contenteditable="true"], input[type="text"], input:not([type])'
    )
  )
    .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
    .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);

  const composer = exact && isVisible(exact) ? exact : list[0];
  if (!composer) return false;

  const val =
    typeof composer.value === 'string'
      ? composer.value.trim()
      : (composer.innerText || composer.textContent || '').trim();
  if (!val) return true;

  let container = composer.parentElement;
  let composerRect = composer.getBoundingClientRect();
  for (let i = 0; i < 4 && container && container !== document.body; i++) {
    const cr = container.getBoundingClientRect();
    if (cr.width >= composerRect.width && cr.top >= window.innerHeight * 0.45) {
      composerRect = cr;
      if (container.querySelectorAll('button, [role="button"]').length > 0) {
        break;
      }
    }
    container = container.parentElement;
  }

  const NON_SEND_RE = /语音|voice|mic|microphone|附加|attach|upload|上传|stop|停止|pause|暂停/i;
  const EXPLICIT_SEND_RE = /发送|send|submit|提交/i;
  const scope = container || document.body;

  const validBtns = Array.from(scope.querySelectorAll('button, [role="button"]')).filter((btn) => {
    if (!isVisible(btn)) return false;
    if (btn.disabled || btn.getAttribute('aria-disabled') === 'true') return false;
    const meta = [
      btn.getAttribute('aria-label') || '',
      btn.getAttribute('title') || '',
      btn.getAttribute('data-testid') || '',
      btn.innerText || '',
    ].join(' ');
    if (NON_SEND_RE.test(meta)) return false;
    const r = btn.getBoundingClientRect();
    return (
      r.top >= composerRect.top - 24 &&
      r.bottom <= composerRect.bottom + 24 &&
      r.left >= composerRect.left + composerRect.width * 0.5
    );
  });
  if (validBtns.length === 0) return false;

  const explicit = validBtns.filter((btn) => {
    const meta = [
      btn.getAttribute('aria-label') || '',
      btn.getAttribute('title') || '',
      btn.getAttribute('data-testid') || '',
      btn.getAttribute('type') || '',
    ].join(' ');
    return EXPLICIT_SEND_RE.test(meta);
  });

  const pool = explicit.length > 0 ? explicit : validBtns;
  pool.sort((a, b) => b.getBoundingClientRect().right - a.getBoundingClientRect().right);
  const sendBtn = pool[0];
  if (typeof sendBtn.click === 'function') sendBtn.click();
  return true;
})()`;

const HAS_COMPOSER_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden') return false;
    const r = el.getBoundingClientRect();
    return r.width > 40 && r.height > 16;
  };
  const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
  if (exact && isVisible(exact)) return true;
  const list = Array.from(
    document.querySelectorAll('textarea, [contenteditable="true"]')
  );
  return list.some(
    (el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45
  );
})()`;

const COMPOSER_NON_EMPTY_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden') return false;
    const r = el.getBoundingClientRect();
    return r.width > 40 && r.height > 16;
  };
  const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
  const list = Array.from(
    document.querySelectorAll('textarea, [contenteditable="true"], input[type="text"], input:not([type])')
  )
    .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
    .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
  const target = exact && isVisible(exact) ? exact : list[0];
  if (!target) return false;
  const val = typeof target.value === 'string'
    ? target.value
    : (target.innerText || target.textContent || '');
  return val.trim().length > 0;
})()`;

function buildDomSetComposerScript(text: string): string {
  return `(() => {
    const TEXT = ${JSON.stringify(text)};
    const isVisible = (el) => {
      if (!el) return false;
      const st = window.getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden') return false;
      const r = el.getBoundingClientRect();
      return r.width > 40 && r.height > 16;
    };
    const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
    const list = Array.from(
      document.querySelectorAll('textarea, [contenteditable="true"], input[type="text"], input:not([type])')
    )
      .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
      .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
    const target = exact && isVisible(exact) ? exact : list[0];
    if (!target) return false;
    target.focus();

    if (target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) {
      const proto = target instanceof HTMLTextAreaElement
        ? HTMLTextAreaElement.prototype
        : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && typeof desc.set === 'function') {
        desc.set.call(target, TEXT);
      } else {
        target.value = TEXT;
      }
      target.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: TEXT }));
      target.dispatchEvent(new Event('change', { bubbles: true }));
      return target.value.trim().length > 0;
    }

    try {
      const sel = window.getSelection();
      if (sel) {
        const range = document.createRange();
        range.selectNodeContents(target);
        sel.removeAllRanges();
        sel.addRange(range);
      }
      document.execCommand('insertText', false, TEXT);
    } catch {
      // ignore execCommand fallback error
    }
    if (!((target.innerText || target.textContent || '').trim())) {
      target.textContent = TEXT;
      target.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: TEXT }));
    }
    return ((target.innerText || target.textContent || '').trim().length > 0);
  })()`;
}

const DISPATCH_ENTER_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden') return false;
    const r = el.getBoundingClientRect();
    return r.width > 40 && r.height > 16;
  };
  const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
  const list = Array.from(
    document.querySelectorAll('textarea, [contenteditable="true"], input[type="text"], input:not([type])')
  )
    .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
    .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
  const target = exact && isVisible(exact) ? exact : list[0];
  if (!target) return false;
  target.focus();
  target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true, cancelable: true }));
  target.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', code: 'Enter', keyCode: 13, which: 13, bubbles: true }));
  return true;
})()`;

function buildExtractConversationScript(maxMessages: number): string {
  return `(() => {
    const MAX_MSGS = ${Math.max(1, Math.min(20, Math.floor(maxMessages)))};
    const SKIP_RE = /^(聊天|通话|邀请|旁聊|新旁聊|主聊天|消息|搜索|分享我的新形象|我换新形象啦|已连接|未连接|连接中|选项\\d+|\\d{1,2}:\\d{2})$/i;
    const CLEAN = (s) => (s || '').replace(/\\s+/g, ' ').trim();

    const isVisible = (el) => {
      if (!el) return false;
      const st = window.getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };

    const isFilteredText = (text) => {
      if (!text) return true;
      if (SKIP_RE.test(CLEAN(text))) return true;
      if (
        text.startsWith('[以下为双 Muse 趣味互动剧场') ||
        text.startsWith('[Dual-Muse Theater')
      ) return true;
      if (text.includes('我换新形象啦') && text.includes('分享我的新形象')) return true;
      return false;
    };

    let colLeft = 0;
    let colRight = window.innerWidth;
    let composerTop = window.innerHeight - 60;
    const composerCandidates = Array.from(
      document.querySelectorAll('textarea, [contenteditable="true"], input')
    )
      .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45 && el.getBoundingClientRect().width > 40)
      .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
    if (composerCandidates[0]) {
      const cr = composerCandidates[0].getBoundingClientRect();
      composerTop = Math.min(composerTop, cr.top - 8);
      colLeft = Math.max(0, cr.left - 80);
      colRight = Math.min(window.innerWidth, cr.right + 80);
    }
    const colWidth = Math.max(160, colRight - colLeft);

    const isRightAligned = (r) => {
      const distLeft = Math.max(0, r.left - colLeft);
      const distRight = Math.max(0, colRight - r.right);
      return distRight < distLeft - 14 && r.left > colLeft + colWidth * 0.16;
    };

    // Tier 1: muse.ai exact bubble classes
    const rawMuse = Array.from(
      document.querySelectorAll('[class*="hatch-chat-groupable-bubble"], [class*="hatch-agent-bubble-bg"]')
    ).filter((el) => {
      if (!el || el.tagName === 'BUTTON' || !isVisible(el)) return false;
      if (el.querySelector('textarea, input')) return false;
      const r = el.getBoundingClientRect();
      if (r.width < 12 || r.height < 12) return false;
      const text = (el.innerText || '').trim();
      return !isFilteredText(text);
    });

    const dedupedMuse = rawMuse.filter(
      (el) => !rawMuse.some((other) => other !== el && el.contains(other) && (other.innerText || '').trim().length >= (el.innerText || '').trim().length * 0.85)
    );

    if (dedupedMuse.length > 0) {
      const items = dedupedMuse.map((el) => {
        const cls = typeof el.className === 'string' ? el.className : '';
        const r = el.getBoundingClientRect();
        const isAssistant =
          cls.includes('hatch-agent-bubble-bg') || Boolean(el.querySelector('[class*="hatch-agent-bubble-bg"]'));
        const role = isAssistant ? 'assistant' : (isRightAligned(r) ? 'user' : 'assistant');
        return { role, text: (el.innerText || '').trim() };
      });
      return items.slice(-MAX_MSGS);
    }

    // Tier 2A: Standard author role attributes or Gemini custom tags
    const roleNodes = Array.from(document.querySelectorAll('[data-message-author-role]')).filter((el) => {
      const role = el.getAttribute('data-message-author-role');
      return (role === 'user' || role === 'assistant' || role === 'model') && isVisible(el) && (el.innerText || '').trim().length > 0;
    });
    if (roleNodes.length > 0) {
      return roleNodes
        .map((el) => ({
          role: el.getAttribute('data-message-author-role') === 'user' ? 'user' : 'assistant',
          text: (el.innerText || '').trim(),
        }))
        .slice(-MAX_MSGS);
    }

    const geminiNodes = Array.from(document.querySelectorAll('user-query, message-content')).filter(
      (el) => isVisible(el) && (el.innerText || '').trim().length > 0
    );
    if (geminiNodes.length > 0) {
      return geminiNodes
        .map((el) => ({
          role: el.tagName === 'USER-QUERY' ? 'user' : 'assistant',
          text: (el.innerText || '').trim(),
        }))
        .slice(-MAX_MSGS);
    }

    // Tier 2B: Column alignment heuristic
    const hasVisibleBg = (el) => {
      const bg = window.getComputedStyle(el).backgroundColor;
      return Boolean(bg && bg !== 'rgba(0, 0, 0, 0)' && bg !== 'transparent');
    };
    const found = [];
    for (const el of document.querySelectorAll('div, article, section')) {
      if (!isVisible(el) || el.querySelector('textarea, input')) continue;
      if (!hasVisibleBg(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.top < 40 || r.bottom >= composerTop) continue;
      if (r.width < 24 || r.width > colWidth * 0.94 || r.height < 20 || r.height > window.innerHeight * 0.78) continue;
      const text = (el.innerText || '').trim();
      if (isFilteredText(text) || text.length > 3500) continue;
      const right = isRightAligned(r);
      found.push({ el, top: r.top, role: right ? 'user' : 'assistant', text });
    }
    const cleanFound = found
      .filter((item) => !found.some((o) => o.el !== item.el && item.el.contains(o.el)))
      .sort((a, b) => a.top - b.top)
      .map(({ role, text }) => ({ role, text }));
    return cleanFound.slice(-MAX_MSGS);
  })()`;
}

const IS_EMPTY_NEW_SIDE_CHAT_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };

  let hasHeader = false;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode())) {
    const t = (node.nodeValue || '').trim();
    if (!/^(新旁聊|New\\s*side\\s*chat)$/i.test(t)) continue;
    const el = node.parentElement;
    if (!el || !isVisible(el)) continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    const r = range.getBoundingClientRect();
    if (r.width > 0 && r.top >= 0 && r.bottom <= 76) {
      hasHeader = true;
      break;
    }
  }
  return hasHeader;
})()`;

const TOP_LEFT_BACK_BTN_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const btns = Array.from(document.querySelectorAll('button'));
  for (const el of btns) {
    if (!isVisible(el)) continue;
    if (el.getAttribute('data-testid') === 'hatch-chat-switcher-trigger') continue;
    const r = el.getBoundingClientRect();
    if (r.top < 64 && r.left < 64 && r.width <= 48 && r.height <= 48) {
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      const topEl = document.elementFromPoint(cx, cy);
      if (topEl && (el.contains(topEl) || topEl.contains(el))) {
        return { x: cx, y: cy };
      }
    }
  }
  return null;
})()`;

async function sendRealClick(wc: WebContents, x: number, y: number): Promise<void> {
  if (wc.isDestroyed()) return;
  const rx = Math.round(x);
  const ry = Math.round(y);
  wc.sendInputEvent({ type: 'mouseDown', x: rx, y: ry, button: 'left', clickCount: 1 });
  await new Promise((r) => setTimeout(r, 25));
  if (wc.isDestroyed()) return;
  wc.sendInputEvent({ type: 'mouseUp', x: rx, y: ry, button: 'left', clickCount: 1 });
}

async function getClickableCenter(
  wc: WebContents,
  selector: string
): Promise<{ x: number; y: number } | null> {
  if (wc.isDestroyed()) return null;
  const script = `(() => {
    const els = document.querySelectorAll(${JSON.stringify(selector)});
    for (const el of els) {
      const st = window.getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
        continue;
      }
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) continue;
      if (r.bottom <= 0 || r.top >= window.innerHeight || r.right <= 0 || r.left >= window.innerWidth) {
        continue;
      }
      const cx = r.left + r.width / 2;
      const cy = r.top + r.height / 2;
      const topEl = document.elementFromPoint(cx, cy);
      if (topEl && (el.contains(topEl) || topEl.contains(el))) {
        return { x: cx, y: cy };
      }
    }
    return null;
  })()`;
  try {
    return (await wc.executeJavaScript(script, true)) as { x: number; y: number } | null;
  } catch {
    return null;
  }
}

export async function extractLastAssistantReply(
  wc: WebContents,
  maxLength = 1500
): Promise<string | null> {
  if (wc.isDestroyed()) return null;
  try {
    const res = (await wc.executeJavaScript(buildExtractLastReplyScript(maxLength), true)) as
      | string
      | null;
    return res && res.trim() ? res.trim() : null;
  } catch {
    return null;
  }
}

export async function injectTheaterMessage(
  wc: WebContents,
  text: string,
  autoSend: boolean
): Promise<boolean> {
  return injectMessageUniversal(wc, text, autoSend, true);
}

export async function waitForComposerReady(
  wc: WebContents,
  timeoutMs = 12_000
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (wc.isDestroyed()) return false;
    if (!wc.isLoading()) {
      try {
        const ready = Boolean(await wc.executeJavaScript(HAS_COMPOSER_SCRIPT, true));
        if (ready) return true;
      } catch {
        // Retry until timeout
      }
    }
    await new Promise((r) => setTimeout(r, 250));
  }
  return false;
}

export async function injectMessageUniversal(
  wc: WebContents,
  text: string,
  autoSend: boolean,
  isVisible: boolean
): Promise<boolean> {
  if (wc.isDestroyed() || !text.trim()) return false;
  try {
    let inserted = false;

    if (isVisible) {
      const focused = Boolean(await wc.executeJavaScript(FOCUS_COMPOSER_SCRIPT, true));
      if (focused && !wc.isDestroyed()) {
        wc.focus();
        await wc.insertText(text);
        inserted = Boolean(await wc.executeJavaScript(COMPOSER_NON_EMPTY_SCRIPT, true));
      }
    }

    if (!inserted && !wc.isDestroyed()) {
      inserted = Boolean(await wc.executeJavaScript(buildDomSetComposerScript(text), true));
    }
    if (!inserted) return false;

    if (autoSend && !wc.isDestroyed()) {
      if (isVisible) {
        wc.sendInputEvent({ type: 'keyDown', keyCode: 'Return' });
        wc.sendInputEvent({ type: 'keyUp', keyCode: 'Return' });
        await new Promise((r) => setTimeout(r, 180));
        if (!wc.isDestroyed()) {
          const stillHasText = Boolean(
            await wc.executeJavaScript(COMPOSER_NON_EMPTY_SCRIPT, true)
          );
          if (stillHasText && !wc.isDestroyed()) {
            await wc.executeJavaScript(FALLBACK_CLICK_SEND_SCRIPT, true);
          }
        }
      } else {
        await new Promise((r) => setTimeout(r, 120));
        if (!wc.isDestroyed()) {
          await wc.executeJavaScript(FALLBACK_CLICK_SEND_SCRIPT, true);
          await new Promise((r) => setTimeout(r, 140));
          if (!wc.isDestroyed()) {
            const stillHasText = Boolean(
              await wc.executeJavaScript(COMPOSER_NON_EMPTY_SCRIPT, true)
            );
            if (stillHasText && !wc.isDestroyed()) {
              await wc.executeJavaScript(DISPATCH_ENTER_SCRIPT, true);
            }
          }
        }
      }
    }
    return true;
  } catch {
    return false;
  }
}

export async function extractRecentConversation(
  wc: WebContents,
  maxMessages = 6,
  maxChars = 2400
): Promise<HandoffContextResult> {
  if (wc.isDestroyed()) return { messages: [], formatted: '' };
  let messages: ConversationMessage[] = [];
  try {
    const raw = (await wc.executeJavaScript(
      buildExtractConversationScript(maxMessages),
      true
    )) as Array<{ role?: string; text?: string }> | null;
    if (Array.isArray(raw)) {
      messages = raw
        .filter((m) => typeof m?.text === 'string' && m.text.trim().length > 0)
        .map((m) => ({
          role: m.role === 'user' ? 'user' : 'assistant',
          text: String(m.text).trim(),
        }));
    }
  } catch {
    messages = [];
  }

  if (messages.length === 0) {
    const fallbackReply = await extractLastAssistantReply(wc, maxChars);
    if (fallbackReply) {
      messages = [{ role: 'assistant', text: fallbackReply }];
    }
  }

  // Keep the newest messages within maxChars
  const selected: ConversationMessage[] = [];
  let totalLen = 0;
  for (let i = messages.length - 1; i >= 0; i--) {
    const item = messages[i];
    const lineLen = item.text.length + 14;
    if (selected.length > 0 && totalLen + lineLen > maxChars) break;
    const clippedText =
      item.text.length > maxChars
        ? `${item.text.slice(0, maxChars - 1)}…`
        : item.text;
    selected.unshift({ role: item.role, text: clippedText });
    totalLen += clippedText.length + 14;
  }

  const formatted = selected
    .map((m) => `${m.role === 'user' ? 'User' : 'Assistant'}: ${m.text}`)
    .join('\n\n');

  return { messages: selected, formatted };
}

export async function pasteImageIntoComposer(
  wc: WebContents,
  image: NativeImage
): Promise<boolean> {
  if (wc.isDestroyed() || image.isEmpty()) return false;
  try {
    const focused = Boolean(await wc.executeJavaScript(FOCUS_COMPOSER_SCRIPT, true));
    if (!focused || wc.isDestroyed()) return false;
    clipboard.writeImage(image);
    wc.focus();
    wc.paste();
    await new Promise((r) => setTimeout(r, 340));
    return true;
  } catch {
    return false;
  }
}

export async function sendComposerSubmit(
  wc: WebContents,
  isVisible: boolean
): Promise<boolean> {
  if (wc.isDestroyed()) return false;
  try {
    const focused = Boolean(await wc.executeJavaScript(FOCUS_COMPOSER_SCRIPT, true));
    if (!focused || wc.isDestroyed()) return false;
    if (isVisible) {
      wc.focus();
      wc.sendInputEvent({ type: 'keyDown', keyCode: 'Return' });
      wc.sendInputEvent({ type: 'keyUp', keyCode: 'Return' });
      await new Promise((r) => setTimeout(r, 180));
    }
    if (!wc.isDestroyed()) {
      const clicked = await wc.executeJavaScript(
        `(() => {
          const isVisible = (el) => {
            if (!el) return false;
            const st = window.getComputedStyle(el);
            if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return false;
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0;
          };
          const NON_SEND_RE = /语音|voice|mic|microphone|附加|attach|upload|上传|stop|停止|pause|暂停/i;
          const EXPLICIT_SEND_RE = /发送|send|submit|提交/i;
          const exact = document.querySelector('textarea[aria-label="消息"], textarea[aria-label="Message"]');
          const list = Array.from(document.querySelectorAll('textarea, [contenteditable="true"], input[type="text"], input:not([type])'))
            .filter((el) => isVisible(el) && el.getBoundingClientRect().top >= window.innerHeight * 0.45)
            .sort((a, b) => b.getBoundingClientRect().top - a.getBoundingClientRect().top);
          const composer = exact && isVisible(exact) ? exact : list[0];
          if (!composer) return false;
          let container = composer.parentElement;
          let cr = composer.getBoundingClientRect();
          for (let i = 0; i < 4 && container && container !== document.body; i++) {
            const r = container.getBoundingClientRect();
            if (r.width >= cr.width && r.top >= window.innerHeight * 0.45) {
              cr = r;
              if (container.querySelectorAll('button, [role="button"]').length > 0) break;
            }
            container = container.parentElement;
          }
          const scope = container || document.body;
          const btns = Array.from(scope.querySelectorAll('button, [role="button"]')).filter((btn) => {
            if (!isVisible(btn) || btn.disabled || btn.getAttribute('aria-disabled') === 'true') return false;
            const meta = [btn.getAttribute('aria-label') || '', btn.getAttribute('title') || '', btn.getAttribute('data-testid') || '', btn.innerText || ''].join(' ');
            if (NON_SEND_RE.test(meta)) return false;
            const br = btn.getBoundingClientRect();
            return br.top >= cr.top - 24 && br.bottom <= cr.bottom + 24 && br.left >= cr.left + cr.width * 0.5;
          });
          if (btns.length === 0) return false;
          const explicit = btns.filter((btn) => EXPLICIT_SEND_RE.test([btn.getAttribute('aria-label') || '', btn.getAttribute('title') || '', btn.getAttribute('data-testid') || '', btn.getAttribute('type') || ''].join(' ')));
          const pool = explicit.length > 0 ? explicit : btns;
          pool.sort((a, b) => b.getBoundingClientRect().right - a.getBoundingClientRect().right);
          pool[0].click();
          return true;
        })()`,
        true
      );
      if (!clicked && !isVisible && !wc.isDestroyed()) {
        await wc.executeJavaScript(DISPATCH_ENTER_SCRIPT, true);
      }
    }
    return true;
  } catch {
    return false;
  }
}

// 2026-12-22 live DOM (muse-B, `聊天 — haha`): the dedicated `hatch-chat-compose` button is gone.
// After the chat-switcher trigger opens the side-chats panel
// (`[data-testid="hatch-side-chats-panel-content"]`), the 「新旁聊」 entry is an untestided
// `BUTTON` whose text node reads 「新旁聊」 / "New side chat" (measured: SPAN.truncate at
// 172,442 42x20 inside a BUTTON with no testid / aria-label). Returns the clickable centre of
// that entry (same visibility + elementFromPoint hit-test rules as `getClickableCenter`), or
// null when the panel is closed or the entry has not rendered yet.
const NEW_SIDE_CHAT_ENTRY_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const panel = document.querySelector('[data-testid="hatch-side-chats-panel-content"]');
  if (!panel || !isVisible(panel)) return null;
  const walker = document.createTreeWalker(panel, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode())) {
    const t = (node.nodeValue || '').trim();
    if (!/^(新旁聊|New\\s*side\\s*chat)$/i.test(t)) continue;
    const el = node.parentElement;
    if (!el || !isVisible(el)) continue;
    const btn = el.closest('button, [role="button"], a');
    const target = btn && isVisible(btn) ? btn : el;
    const r = target.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    if (cx < 0 || cy < 0 || cx >= window.innerWidth || cy >= window.innerHeight) continue;
    const topEl = document.elementFromPoint(cx, cy);
    if (topEl && (target.contains(topEl) || topEl.contains(target))) return { x: cx, y: cy };
    return null;
  }
  return null;
})()`;

async function getNewSideChatEntryCenter(wc: WebContents): Promise<{ x: number; y: number } | null> {
  if (wc.isDestroyed()) return null;
  try {
    return (await wc.executeJavaScript(NEW_SIDE_CHAT_ENTRY_SCRIPT, true)) as {
      x: number;
      y: number;
    } | null;
  } catch {
    return null;
  }
}

// rev67 follow-up #4 (Electron 40.9.3, live muse.ai): the side-chats panel content renders
// asynchronously and comes in two shapes — the thread-list view (legacy `hatch-chat-compose`
// button) or the empty state (the 「新旁聊」 entry). Poll for either for up to 2 s and click
// whichever becomes clickable first.
// rev67 follow-up #6 (2026-12-22 live DOM): the trigger sometimes opens the chat switcher
// (主聊天 / 旁聊 tabs) instead of the side-chats list, so neither shape exists until the
// 「旁聊」 tab is clicked. That tab is only clicked when the 主聊天 tab is visible too, so a
// thread literally named 「旁聊」 is never clicked.
const SIDE_CHAT_PANEL_WAIT_MS = 2000;
const SIDE_CHAT_POLL_MS = 150;

const SIDE_CHAT_SWITCHER_TAB_SCRIPT = `(() => {
  const isVisible = (el) => {
    if (!el) return false;
    const st = window.getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) {
      return false;
    }
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const tabs = [];
  for (const el of document.querySelectorAll('button, [role="tab"], [role="button"]')) {
    if (!isVisible(el)) continue;
    const t = (el.innerText || '').trim();
    if (t !== '主聊天' && t !== '旁聊' && t !== 'Main chat' && t !== 'Side chat') continue;
    // 2026-12-22 live side-chats panel (muse.ai, Electron 40.9.3): the main chat is a thread
    // row (DIV[role="button"][data-testid="hatch-thread-row"], innerText 「主聊天」) and the
    // side-chat section header is H3 > BUTTON (innerText 「旁聊」). Neither is a switcher tab;
    // skip both so the section header is not clicked while the panel still has no compose /
    // entry (measured: clicking it expands the 旁聊 list, panelText gains another thread).
    if (el.closest('[data-testid="hatch-thread-row"]')) continue;
    if (el.closest('h1, h2, h3, h4, h5, h6')) continue;
    tabs.push([t, el]);
  }
  const hasMain = tabs.some(([t]) => t === '主聊天' || t === 'Main chat');
  const tab = tabs.find(([t]) => t === '旁聊' || t === 'Side chat');
  if (!hasMain || !tab) return null;
  const r = tab[1].getBoundingClientRect();
  const cx = r.left + r.width / 2;
  const cy = r.top + r.height / 2;
  if (cx < 0 || cy < 0 || cx >= window.innerWidth || cy >= window.innerHeight) return null;
  const topEl = document.elementFromPoint(cx, cy);
  if (topEl && (tab[1].contains(topEl) || topEl.contains(tab[1]))) return { x: cx, y: cy };
  return null;
})()`;

async function getSideChatSwitcherTabCenter(wc: WebContents): Promise<{ x: number; y: number } | null> {
  if (wc.isDestroyed()) return null;
  try {
    return (await wc.executeJavaScript(SIDE_CHAT_SWITCHER_TAB_SCRIPT, true)) as {
      x: number;
      y: number;
    } | null;
  } catch {
    return null;
  }
}

const SIDE_CHAT_PANEL_VISIBLE_SCRIPT = `(() => {
  const el = document.querySelector('[data-testid="hatch-side-chats-panel-content"]');
  if (!el) return false;
  const st = window.getComputedStyle(el);
  if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity) === 0) return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
})()`;

async function isSideChatPanelOpen(wc: WebContents): Promise<boolean> {
  if (wc.isDestroyed()) return false;
  try {
    return Boolean(await wc.executeJavaScript(SIDE_CHAT_PANEL_VISIBLE_SCRIPT, true));
  } catch {
    return false;
  }
}

async function clickPanelNewSideChat(wc: WebContents): Promise<boolean> {
  const deadline = Date.now() + SIDE_CHAT_PANEL_WAIT_MS;
  let tabClicked = false;
  for (;;) {
    if (wc.isDestroyed()) return false;
    const compose = await getClickableCenter(wc, '[data-testid="hatch-chat-compose"]');
    if (compose) {
      await sendRealClick(wc, compose.x, compose.y);
      return true;
    }
    const entry = await getNewSideChatEntryCenter(wc);
    if (entry) {
      await sendRealClick(wc, entry.x, entry.y);
      return true;
    }
    // Switcher form: click the 「旁聊」 tab once, then give the list a poll cycle to render.
    if (!tabClicked) {
      const tab = await getSideChatSwitcherTabCenter(wc);
      if (tab) {
        tabClicked = true;
        await sendRealClick(wc, tab.x, tab.y);
        await new Promise((r) => setTimeout(r, SIDE_CHAT_POLL_MS));
        continue;
      }
    }
    if (Date.now() >= deadline) return false;
    await new Promise((r) => setTimeout(r, SIDE_CHAT_POLL_MS));
  }
}

export async function clickNewSideChat(wc: WebContents): Promise<boolean> {
  if (wc.isDestroyed()) return false;
  try {
    const directCompose = await getClickableCenter(wc, '[data-testid="hatch-chat-compose"]');
    if (directCompose) {
      await sendRealClick(wc, directCompose.x, directCompose.y);
      return true;
    }

    const hasEmptyHeader = Boolean(
      await wc.executeJavaScript(IS_EMPTY_NEW_SIDE_CHAT_SCRIPT, true)
    );
    if (hasEmptyHeader) {
      const existing = await extractLastAssistantReply(wc, 400);
      if (!existing) return true;
    }

    // Panel already open (e.g. the user left it open, or the wide layout docks it): click the
    // compose button / 「新旁聊」 entry straight away instead of clicking the trigger again (which
    // would close the panel). The panel is visible but its content may still be rendering.
    if (await isSideChatPanelOpen(wc)) {
      return await clickPanelNewSideChat(wc);
    }

    let trigger = await getClickableCenter(wc, '[data-testid="hatch-chat-switcher-trigger"]');
    if (!trigger) {
      const backBtn = (await wc.executeJavaScript(TOP_LEFT_BACK_BTN_SCRIPT, true)) as {
        x: number;
        y: number;
      } | null;
      if (backBtn) {
        await sendRealClick(wc, backBtn.x, backBtn.y);
        await new Promise((r) => setTimeout(r, 380));
        if (wc.isDestroyed()) return false;
        trigger = await getClickableCenter(wc, '[data-testid="hatch-chat-switcher-trigger"]');
      }
    }

    if (!trigger) return false;
    await sendRealClick(wc, trigger.x, trigger.y);
    await new Promise((r) => setTimeout(r, 380));
    if (wc.isDestroyed()) return false;
    return await clickPanelNewSideChat(wc);
  } catch {
    return false;
  }
}
