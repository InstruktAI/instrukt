/*!
 * instrukt website chat widget — framework-free Shadow DOM custom element.
 * Strict DOM-node rendering only; zero third-party cookies.
 */
(function () {
  "use strict";

  if (typeof window === "undefined" || typeof document === "undefined") {
    return;
  }

  var CURRENT_SCRIPT = document.currentScript;
  var ALLOWED_IMAGE_ORIGINS = /*__INSTRUKT_ALLOWED_IMAGE_ORIGINS__*/[];

  var SHAPE_PROFILES = {
    soft: {
      radius: "16px",
      line: "1px",
      bubbleRadius: "14px",
      launcherRadius: "9999px",
      panelWidth: "380px",
      panelHeight: "560px"
    },
    sharp: {
      radius: "4px",
      line: "1px",
      bubbleRadius: "4px",
      launcherRadius: "6px",
      panelWidth: "380px",
      panelHeight: "560px"
    },
    round: {
      radius: "24px",
      line: "1px",
      bubbleRadius: "18px",
      launcherRadius: "9999px",
      panelWidth: "390px",
      panelHeight: "570px"
    }
  };

  var COLOR_PROFILES = {
    neutral: {
      light: {
        accent: "#1F2937",
        background: "#FFFFFF",
        text: "#14161A",
        subtle: "#565B66",
        soft: "#F2F4F7",
        lineColour: "#D5D8DE",
        shadow: "rgba(12, 13, 16, 0.14)"
      },
      dark: {
        accent: "#E5E7EB",
        background: "#16181D",
        text: "#F2F2F0",
        subtle: "#A9ACB4",
        soft: "#23262E",
        lineColour: "#343843",
        shadow: "rgba(0, 0, 0, 0.38)"
      }
    },
    instrukt: {
      light: {
        accent: "#3990FF",
        background: "#FFFFFF",
        text: "#14161A",
        subtle: "#565B66",
        soft: "#F0F2F5",
        lineColour: "#D5D8DE",
        shadow: "rgba(12, 13, 16, 0.14)"
      },
      dark: {
        accent: "#3990FF",
        background: "#15171C",
        text: "#F2F2F0",
        subtle: "#A9ACB4",
        soft: "#23262E",
        lineColour: "#343843",
        shadow: "rgba(0, 0, 0, 0.35)"
      }
    },
    warm: {
      light: {
        accent: "#C2592B",
        background: "#FFFDF9",
        text: "#1F1B16",
        subtle: "#665E55",
        soft: "#F5EFE6",
        lineColour: "#E2D7C8",
        shadow: "rgba(31, 27, 22, 0.14)"
      },
      dark: {
        accent: "#E07A4B",
        background: "#1B1714",
        text: "#F5EFE6",
        subtle: "#B8AEA2",
        soft: "#29231E",
        lineColour: "#3D342D",
        shadow: "rgba(0, 0, 0, 0.42)"
      }
    },
    ocean: {
      light: {
        accent: "#0F766E",
        background: "#FFFFFF",
        text: "#0F172A",
        subtle: "#475569",
        soft: "#F0F9F8",
        lineColour: "#CBD5E1",
        shadow: "rgba(15, 23, 42, 0.14)"
      },
      dark: {
        accent: "#2DD4BF",
        background: "#0F172A",
        text: "#F1F5F9",
        subtle: "#94A3B8",
        soft: "#1E293B",
        lineColour: "#334155",
        shadow: "rgba(0, 0, 0, 0.45)"
      }
    }
  };

  function parseRgb(colour) {
    if (!colour || typeof colour !== "string") {
      return null;
    }
    var trimmed = colour.trim();
    var hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(trimmed);
    if (hex) {
      var raw = hex[1];
      if (raw.length === 3) {
        return [
          parseInt(raw[0] + raw[0], 16),
          parseInt(raw[1] + raw[1], 16),
          parseInt(raw[2] + raw[2], 16),
          1
        ];
      }
      return [
        parseInt(raw.slice(0, 2), 16),
        parseInt(raw.slice(2, 4), 16),
        parseInt(raw.slice(4, 6), 16),
        1
      ];
    }
    var rgb = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+))?\s*\)$/i.exec(trimmed);
    if (rgb) {
      return [
        Number(rgb[1]),
        Number(rgb[2]),
        Number(rgb[3]),
        rgb[4] === undefined ? 1 : Number(rgb[4])
      ];
    }
    return null;
  }

  function relativeLuminance(rgb) {
    if (!rgb) {
      return null;
    }
    var channels = [rgb[0], rgb[1], rgb[2]].map(function (v) {
      var c = Math.max(0, Math.min(255, v)) / 255;
      return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
  }

  function contrastOnColour(colour) {
    var lum = relativeLuminance(parseRgb(colour));
    if (lum === null) {
      return "#FFFFFF";
    }
    return lum > 0.2 ? "#0C0D10" : "#FFFFFF";
  }

  function detectHostTheme() {
    var rootStyle = window.getComputedStyle ? window.getComputedStyle(document.documentElement) : null;
    var bodyStyle = document.body && window.getComputedStyle ? window.getComputedStyle(document.body) : null;
    var scheme = (bodyStyle && bodyStyle.colorScheme) || (rootStyle && rootStyle.colorScheme) || "";
    if (scheme === "dark") {
      return "dark";
    }
    if (scheme === "light") {
      return "light";
    }
    var bgCandidates = [
      bodyStyle && bodyStyle.backgroundColor,
      rootStyle && rootStyle.backgroundColor
    ];
    for (var i = 0; i < bgCandidates.length; i++) {
      var parsed = parseRgb(bgCandidates[i]);
      if (parsed && parsed[3] > 0.05) {
        var lum = relativeLuminance(parsed);
        if (lum !== null) {
          return lum < 0.35 ? "dark" : "light";
        }
      }
    }
    if (window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches) {
      return "dark";
    }
    return "light";
  }

  function deriveBaseEndpoint(attrEndpoint) {
    if (attrEndpoint && attrEndpoint.trim()) {
      return attrEndpoint.trim().replace(/\/+$/, "");
    }
    if (CURRENT_SCRIPT && CURRENT_SCRIPT.src) {
      try {
        var parsed = new URL(CURRENT_SCRIPT.src, window.location.href);
        parsed.search = "";
        parsed.hash = "";
        return parsed.toString().replace(/\/widget\.js$/, "").replace(/\/+$/, "");
      } catch (_err) {
        return "";
      }
    }
    return "";
  }

  function originOf(urlText) {
    try {
      var parsed = new URL(urlText);
      return parsed.protocol === "https:" ? parsed.origin : null;
    } catch (_err) {
      return null;
    }
  }

  function safeLinkHref(raw) {
    if (typeof raw !== "string") {
      return null;
    }
    try {
      var parsed = new URL(raw);
      if (parsed.protocol === "https:" || parsed.protocol === "mailto:" || parsed.protocol === "tel:") {
        return parsed.toString();
      }
      return null;
    } catch (_err) {
      return null;
    }
  }

  function safeImageSrc(raw, connectorOrigin) {
    if (typeof raw !== "string") {
      return null;
    }
    try {
      var parsed = new URL(raw);
      if (parsed.protocol !== "https:") {
        return null;
      }
      var hostOrigin = window.location.origin;
      if (
        parsed.origin === hostOrigin ||
        (connectorOrigin && parsed.origin === connectorOrigin) ||
        (Array.isArray(ALLOWED_IMAGE_ORIGINS) && ALLOWED_IMAGE_ORIGINS.indexOf(parsed.origin) !== -1)
      ) {
        return parsed.toString();
      }
      return null;
    } catch (_err) {
      return null;
    }
  }

  function randomClientId() {
    if (window.crypto && typeof window.crypto.randomUUID === "function") {
      return "m-" + window.crypto.randomUUID();
    }
    return "m-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 12);
  }

  function storageKey(endpoint) {
    return "instrukt_chat::" + endpoint;
  }

  function loadSession(endpoint) {
    try {
      var raw = window.localStorage.getItem(storageKey(endpoint));
      if (!raw) {
        return null;
      }
      var parsed = JSON.parse(raw);
      if (parsed && typeof parsed.bearerToken === "string" && typeof parsed.conversationId === "string") {
        return {
          conversationId: parsed.conversationId,
          bearerToken: parsed.bearerToken
        };
      }
    } catch (_err) {
      return null;
    }
    return null;
  }

  function saveSession(endpoint, session) {
    try {
      if (!session) {
        window.localStorage.removeItem(storageKey(endpoint));
      } else {
        window.localStorage.setItem(
          storageKey(endpoint),
          JSON.stringify({
            conversationId: session.conversationId,
            bearerToken: session.bearerToken
          })
        );
      }
    } catch (_err) {
      // Ignore storage quota or private-mode restrictions.
    }
  }

  function renderInlineNodes(nodes, parent, connectorOrigin) {
    if (!Array.isArray(nodes)) {
      return;
    }
    for (var i = 0; i < nodes.length; i++) {
      var node = nodes[i];
      if (!node || typeof node !== "object") {
        continue;
      }
      switch (node.type) {
        case "text":
          parent.appendChild(document.createTextNode(String(node.text || "")));
          break;
        case "code": {
          var codeEl = document.createElement("code");
          codeEl.className = "ic-inline-code";
          codeEl.textContent = String(node.text || "");
          parent.appendChild(codeEl);
          break;
        }
        case "strong": {
          var strongEl = document.createElement("strong");
          renderInlineNodes(node.children, strongEl, connectorOrigin);
          parent.appendChild(strongEl);
          break;
        }
        case "emphasis": {
          var emEl = document.createElement("em");
          renderInlineNodes(node.children, emEl, connectorOrigin);
          parent.appendChild(emEl);
          break;
        }
        case "strikethrough": {
          var delEl = document.createElement("del");
          renderInlineNodes(node.children, delEl, connectorOrigin);
          parent.appendChild(delEl);
          break;
        }
        case "link": {
          var href = safeLinkHref(node.href);
          if (!href) {
            renderInlineNodes(node.children, parent, connectorOrigin);
            break;
          }
          var aEl = document.createElement("a");
          aEl.className = "ic-link";
          aEl.href = href;
          if (href.indexOf("https:") === 0) {
            aEl.target = "_blank";
            aEl.rel = "noopener noreferrer nofollow";
          }
          if (node.title) {
            aEl.title = String(node.title);
          }
          renderInlineNodes(node.children, aEl, connectorOrigin);
          parent.appendChild(aEl);
          break;
        }
        case "image": {
          var allowedSrc = safeImageSrc(node.src, connectorOrigin);
          if (allowedSrc) {
            var imgEl = document.createElement("img");
            imgEl.className = "ic-image";
            imgEl.src = allowedSrc;
            imgEl.alt = String(node.alt || "");
            imgEl.referrerPolicy = "no-referrer";
            imgEl.loading = "lazy";
            if (node.title) {
              imgEl.title = String(node.title);
            }
            parent.appendChild(imgEl);
          } else {
            var fallbackHref = safeLinkHref(node.src);
            if (fallbackHref) {
              var linkEl = document.createElement("a");
              linkEl.className = "ic-link";
              linkEl.href = fallbackHref;
              linkEl.target = "_blank";
              linkEl.rel = "noopener noreferrer nofollow";
              linkEl.textContent = String(node.alt || fallbackHref);
              parent.appendChild(linkEl);
            } else if (node.alt) {
              parent.appendChild(document.createTextNode(String(node.alt)));
            }
          }
          break;
        }
        case "soft_break":
          parent.appendChild(document.createTextNode(" "));
          break;
        case "hard_break":
          parent.appendChild(document.createElement("br"));
          break;
        default:
          break;
      }
    }
  }

  function renderBlockNodes(blocks, parent, connectorOrigin) {
    if (!Array.isArray(blocks)) {
      return;
    }
    for (var i = 0; i < blocks.length; i++) {
      var block = blocks[i];
      if (!block || typeof block !== "object") {
        continue;
      }
      switch (block.type) {
        case "paragraph": {
          var p = document.createElement("p");
          p.className = "ic-p";
          renderInlineNodes(block.children, p, connectorOrigin);
          parent.appendChild(p);
          break;
        }
        case "heading": {
          var level = Math.max(1, Math.min(6, Number(block.level) || 3));
          var h = document.createElement("h" + level);
          h.className = "ic-h ic-h" + level;
          renderInlineNodes(block.children, h, connectorOrigin);
          parent.appendChild(h);
          break;
        }
        case "code_block": {
          var wrap = document.createElement("div");
          wrap.className = "ic-code-wrap";
          var bar = document.createElement("div");
          bar.className = "ic-code-bar";
          var langSpan = document.createElement("span");
          langSpan.className = "ic-code-lang";
          langSpan.textContent = block.lang ? String(block.lang) : "code";
          var copyBtn = document.createElement("button");
          copyBtn.type = "button";
          copyBtn.className = "ic-copy-btn";
          copyBtn.textContent = "Copy";
          (function (codeText, btn) {
            btn.addEventListener("click", function () {
              if (navigator.clipboard && navigator.clipboard.writeText) {
                navigator.clipboard.writeText(codeText).then(function () {
                  btn.textContent = "Copied";
                  window.setTimeout(function () {
                    btn.textContent = "Copy";
                  }, 1500);
                }).catch(function () {
                  btn.textContent = "Copy";
                });
              }
            });
          })(String(block.text || ""), copyBtn);
          bar.appendChild(langSpan);
          bar.appendChild(copyBtn);
          var pre = document.createElement("pre");
          pre.className = "ic-pre";
          var code = document.createElement("code");
          code.textContent = String(block.text || "");
          pre.appendChild(code);
          wrap.appendChild(bar);
          wrap.appendChild(pre);
          parent.appendChild(wrap);
          break;
        }
        case "block_quote": {
          var bq = document.createElement("blockquote");
          bq.className = "ic-quote";
          renderBlockNodes(block.children, bq, connectorOrigin);
          parent.appendChild(bq);
          break;
        }
        case "list": {
          var listEl = document.createElement(block.ordered ? "ol" : "ul");
          listEl.className = "ic-list";
          if (block.ordered && block.start && block.start !== 1) {
            listEl.start = Number(block.start);
          }
          var items = Array.isArray(block.items) ? block.items : [];
          for (var j = 0; j < items.length; j++) {
            var li = document.createElement("li");
            if (typeof items[j].checked === "boolean") {
              var box = document.createElement("input");
              box.type = "checkbox";
              box.disabled = true;
              box.checked = items[j].checked;
              box.className = "ic-task-box";
              li.appendChild(box);
            }
            renderBlockNodes(items[j].children, li, connectorOrigin);
            listEl.appendChild(li);
          }
          parent.appendChild(listEl);
          break;
        }
        case "table": {
          var scroll = document.createElement("div");
          scroll.className = "ic-table-wrap";
          var table = document.createElement("table");
          table.className = "ic-table";
          var alignments = Array.isArray(block.alignments) ? block.alignments : [];
          if (Array.isArray(block.header) && block.header.length > 0) {
            var thead = document.createElement("thead");
            var htr = document.createElement("tr");
            for (var c = 0; c < block.header.length; c++) {
              var th = document.createElement("th");
              if (alignments[c] && alignments[c] !== "none") {
                th.style.textAlign = alignments[c];
              }
              renderInlineNodes(block.header[c], th, connectorOrigin);
              htr.appendChild(th);
            }
            thead.appendChild(htr);
            table.appendChild(thead);
          }
          if (Array.isArray(block.rows) && block.rows.length > 0) {
            var tbody = document.createElement("tbody");
            for (var r = 0; r < block.rows.length; r++) {
              var tr = document.createElement("tr");
              var cells = Array.isArray(block.rows[r]) ? block.rows[r] : [];
              for (var k = 0; k < cells.length; k++) {
                var td = document.createElement("td");
                if (alignments[k] && alignments[k] !== "none") {
                  td.style.textAlign = alignments[k];
                }
                renderInlineNodes(cells[k], td, connectorOrigin);
                tr.appendChild(td);
              }
              tbody.appendChild(tr);
            }
            table.appendChild(tbody);
          }
          scroll.appendChild(table);
          parent.appendChild(scroll);
          break;
        }
        case "rule":
          parent.appendChild(document.createElement("hr"));
          break;
        default:
          break;
      }
    }
  }

  function sanitizeCssValue(raw) {
    if (!raw || typeof raw !== "string") {
      return null;
    }
    var trimmed = raw.trim();
    if (!trimmed || /[;{}<>]/.test(trimmed)) {
      return null;
    }
    return trimmed;
  }

  function buildStylesheet(opts) {
    var shape = SHAPE_PROFILES[opts.shape] || SHAPE_PROFILES.soft;
    var paletteGroup = COLOR_PROFILES[opts.color] || COLOR_PROFILES.neutral;
    var palette = paletteGroup[opts.theme] || paletteGroup.light;

    var accent = sanitizeCssValue(opts.accent) || palette.accent;
    var fallbackOnAccent = contrastOnColour(accent);
    var radius = sanitizeCssValue(opts.radius) || shape.radius;
    var line = sanitizeCssValue(opts.line) || shape.line;
    var background = sanitizeCssValue(opts.background) || palette.background;
    var text = sanitizeCssValue(opts.text) || palette.text;
    var font = sanitizeCssValue(opts.font) || "inherit";
    var side = opts.position === "left" ? "left: 20px; right: auto;" : "right: 20px; left: auto;";

    return [
      ":host {",
      "  --instrukt-chat-accent: " + accent + ";",
      "  --instrukt-chat-on-accent: " + fallbackOnAccent + ";",
      "  --instrukt-chat-radius: " + radius + ";",
      "  --instrukt-chat-bubble-radius: " + shape.bubbleRadius + ";",
      "  --instrukt-chat-launcher-radius: " + shape.launcherRadius + ";",
      "  --instrukt-chat-line: " + line + ";",
      "  --instrukt-chat-background: " + background + ";",
      "  --instrukt-chat-text: " + text + ";",
      "  --instrukt-chat-subtle: " + palette.subtle + ";",
      "  --instrukt-chat-soft: " + palette.soft + ";",
      "  --instrukt-chat-line-colour: " + palette.lineColour + ";",
      "  --instrukt-chat-shadow: " + palette.shadow + ";",
      "  --instrukt-chat-layer: 2147483000;",
      "  --instrukt-chat-font: " + font + ";",
      "  position: fixed;",
      "  bottom: 20px;",
      "  " + side,
      "  z-index: var(--instrukt-chat-layer);",
      "  font-family: var(--instrukt-chat-font, inherit);",
      "  font-size: 14px;",
      "  line-height: 1.45;",
      "  color: var(--instrukt-chat-text);",
      "  box-sizing: border-box;",
      "}",
      "@supports (color: oklch(from red l c h)) {",
      "  :host {",
      "    --instrukt-chat-on-accent: oklch(from var(--instrukt-chat-accent) clamp(0, (0.62 - l) * 9999, 1) 0 0);",
      "  }",
      "}",
      "*, *::before, *::after { box-sizing: border-box; }",
      ".ic-root {",
      "  all: initial;",
      "  display: flex; flex-direction: column; align-items: flex-end; gap: 12px;",
      "  box-sizing: border-box;",
      "  font-family: var(--instrukt-chat-font, inherit);",
      "  font-size: 14px; line-height: 1.45; letter-spacing: normal;",
      "  color: var(--instrukt-chat-text);",
      "}",
      ".ic-launcher {",
      "  appearance: none; border: none; cursor: pointer;",
      "  background: var(--instrukt-chat-accent);",
      "  color: var(--instrukt-chat-on-accent);",
      "  border-radius: var(--instrukt-chat-launcher-radius);",
      "  height: 52px; min-width: 52px; padding: 0 18px;",
      "  font-family: inherit; font-size: 14px; font-weight: 600;",
      "  box-shadow: 0 10px 28px var(--instrukt-chat-shadow);",
      "  display: inline-flex; align-items: center; justify-content: center; gap: 8px;",
      "}",
      ".ic-panel {",
      "  width: min(" + shape.panelWidth + ", calc(100vw - 32px));",
      "  height: min(" + shape.panelHeight + ", calc(100vh - 104px));",
      "  background: var(--instrukt-chat-background);",
      "  color: var(--instrukt-chat-text);",
      "  border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour);",
      "  border-radius: var(--instrukt-chat-radius);",
      "  box-shadow: 0 16px 48px var(--instrukt-chat-shadow);",
      "  display: none; flex-direction: column; overflow: hidden;",
      "}",
      ".ic-panel.ic-open { display: flex; }",
      ".ic-header {",
      "  display: flex; align-items: center; justify-content: space-between;",
      "  padding: 14px 16px;",
      "  border-bottom: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour);",
      "}",
      ".ic-title { font-weight: 600; font-size: 15px; }",
      ".ic-close {",
      "  appearance: none; background: transparent; border: none; cursor: pointer;",
      "  color: var(--instrukt-chat-subtle); font-size: 18px; line-height: 1; padding: 4px 6px;",
      "}",
      ".ic-messages {",
      "  flex: 1 1 auto; overflow-y: auto; padding: 14px 16px;",
      "  display: flex; flex-direction: column; gap: 10px;",
      "}",
      ".ic-msg {",
      "  max-width: 88%; padding: 10px 13px;",
      "  border-radius: var(--instrukt-chat-bubble-radius);",
      "  word-wrap: break-word; overflow-wrap: anywhere;",
      "}",
      ".ic-msg-visitor {",
      "  align-self: flex-end;",
      "  background: var(--instrukt-chat-accent);",
      "  color: var(--instrukt-chat-on-accent);",
      "}",
      ".ic-msg-agent {",
      "  align-self: flex-start;",
      "  background: var(--instrukt-chat-soft);",
      "  color: var(--instrukt-chat-text);",
      "}",
      ".ic-msg-notice {",
      "  align-self: center; max-width: 96%;",
      "  font-size: 12.5px; color: var(--instrukt-chat-subtle);",
      "  border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour);",
      "  background: transparent;",
      "}",
      ".ic-p { margin: 0 0 8px 0; } .ic-p:last-child { margin-bottom: 0; }",
      ".ic-h { margin: 8px 0 6px 0; font-weight: 600; line-height: 1.3; }",
      ".ic-h1 { font-size: 1.15em; } .ic-h2 { font-size: 1.08em; } .ic-h3 { font-size: 1em; }",
      ".ic-list { margin: 4px 0 8px 0; padding-left: 20px; }",
      ".ic-quote { margin: 6px 0; padding: 4px 10px; border-left: 3px solid var(--instrukt-chat-accent); color: var(--instrukt-chat-subtle); }",
      ".ic-link { color: inherit; text-decoration: underline; }",
      ".ic-inline-code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.9em; padding: 1px 4px; border-radius: 4px; background: rgba(127,127,127,0.16); }",
      ".ic-code-wrap { margin: 8px 0; border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour); border-radius: 8px; overflow: hidden; }",
      ".ic-code-bar { display: flex; justify-content: space-between; align-items: center; padding: 4px 8px; font-size: 11px; color: var(--instrukt-chat-subtle); border-bottom: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour); }",
      ".ic-copy-btn { appearance: none; border: none; background: transparent; color: inherit; cursor: pointer; font-size: 11px; font-weight: 600; }",
      ".ic-pre { margin: 0; padding: 8px 10px; overflow-x: auto; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }",
      ".ic-table-wrap { overflow-x: auto; margin: 8px 0; }",
      ".ic-table { border-collapse: collapse; width: 100%; font-size: 12.5px; }",
      ".ic-table th, .ic-table td { border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour); padding: 4px 8px; text-align: left; }",
      ".ic-image { max-width: 100%; height: auto; border-radius: 8px; display: block; margin: 6px 0; }",
      ".ic-activity { padding: 6px 16px; display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: var(--instrukt-chat-subtle); }",
      ".ic-activity:empty { display: none; }",
      ".ic-tool-row { padding: 5px 8px; border-radius: 6px; background: var(--instrukt-chat-soft); border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour); }",
      ".ic-tool-head { font-weight: 600; }",
      ".ic-tool-out { margin-top: 3px; white-space: pre-wrap; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11.5px; }",
      ".ic-working { font-style: italic; }",
      ".ic-form {",
      "  display: flex; gap: 8px; padding: 10px 12px;",
      "  border-top: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour);",
      "}",
      ".ic-input {",
      "  flex: 1 1 auto; min-width: 0; resize: none;",
      "  border: var(--instrukt-chat-line) solid var(--instrukt-chat-line-colour);",
      "  border-radius: 10px; padding: 8px 10px;",
      "  background: transparent; color: var(--instrukt-chat-text);",
      "  font-family: inherit; font-size: 14px;",
      "}",
      ".ic-send {",
      "  appearance: none; border: none; cursor: pointer;",
      "  border-radius: 10px; padding: 0 14px;",
      "  background: var(--instrukt-chat-accent);",
      "  color: var(--instrukt-chat-on-accent);",
      "  font-family: inherit; font-size: 13.5px; font-weight: 600;",
      "}",
      ".ic-send:disabled { opacity: 0.5; cursor: default; }"
    ].join("\n");
  }

  function InstruktChatElement() {
    var self = Reflect.construct(HTMLElement, [], InstruktChatElement);
    self._shadow = self.attachShadow({ mode: "open" });
    self._styleEl = document.createElement("style");
    self._seenSeqs = Object.create(null);
    self._toolRows = Object.create(null);
    self._workingEl = null;
    self._abort = null;
    self._reconnectTimer = null;
    self._observer = null;
    self._open = false;
    self._session = null;
    self._lastEventId = 0;
    self._endpoint = "";
    self._connectorOrigin = null;
    return self;
  }

  InstruktChatElement.prototype = Object.create(HTMLElement.prototype);
  InstruktChatElement.prototype.constructor = InstruktChatElement;

  InstruktChatElement.prototype.connectedCallback = function () {
    this._endpoint = deriveBaseEndpoint(this.getAttribute("data-endpoint"));
    this._connectorOrigin = originOf(this._endpoint);
    this._buildDom();
    this._applyTheme();
    this._observeHostTheme();
    this._session = this._endpoint ? loadSession(this._endpoint) : null;
    this._lastEventId = 0;
    if (this._session && this._endpoint) {
      this._connectStream(0);
    }
  };

  InstruktChatElement.prototype.disconnectedCallback = function () {
    this._stopStream();
    if (this._observer) {
      this._observer.disconnect();
      this._observer = null;
    }
  };

  InstruktChatElement.prototype._resolvedTheme = function () {
    var explicit = (this.getAttribute("data-theme") || "auto").toLowerCase();
    if (explicit === "light" || explicit === "dark") {
      return explicit;
    }
    return detectHostTheme();
  };

  InstruktChatElement.prototype._applyTheme = function () {
    this._styleEl.textContent = buildStylesheet({
      shape: (this.getAttribute("data-shape") || "soft").toLowerCase(),
      color: (this.getAttribute("data-color") || "neutral").toLowerCase(),
      theme: this._resolvedTheme(),
      accent: this.getAttribute("data-accent"),
      radius: this.getAttribute("data-radius"),
      line: this.getAttribute("data-line"),
      background: this.getAttribute("data-background"),
      text: this.getAttribute("data-text"),
      font: this.getAttribute("data-font"),
      position: (this.getAttribute("data-position") || "right").toLowerCase()
    });
  };

  InstruktChatElement.prototype._observeHostTheme = function () {
    var self = this;
    if (typeof MutationObserver === "undefined") {
      return;
    }
    this._observer = new MutationObserver(function () {
      self._applyTheme();
    });
    var opts = { attributes: true, attributeFilter: ["class", "style", "data-theme", "data-color-scheme"] };
    this._observer.observe(document.documentElement, opts);
    if (document.body) {
      this._observer.observe(document.body, opts);
    }
  };

  InstruktChatElement.prototype._buildDom = function () {
    var self = this;
    while (this._shadow.firstChild) {
      this._shadow.removeChild(this._shadow.firstChild);
    }
    this._shadow.appendChild(this._styleEl);

    var root = document.createElement("div");
    root.className = "ic-root";

    var panel = document.createElement("section");
    panel.className = "ic-panel";
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", this.getAttribute("data-title") || "Chat");

    var header = document.createElement("div");
    header.className = "ic-header";
    var title = document.createElement("span");
    title.className = "ic-title";
    title.textContent = this.getAttribute("data-title") || "Chat";
    var closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "ic-close";
    closeBtn.setAttribute("aria-label", "Close chat");
    closeBtn.textContent = "\u00D7";
    closeBtn.addEventListener("click", function () {
      self._setOpen(false);
    });
    header.appendChild(title);
    header.appendChild(closeBtn);

    var messages = document.createElement("div");
    messages.className = "ic-messages";
    messages.setAttribute("aria-live", "polite");

    var activity = document.createElement("div");
    activity.className = "ic-activity";

    var form = document.createElement("form");
    form.className = "ic-form";
    var input = document.createElement("textarea");
    input.className = "ic-input";
    input.rows = 1;
    input.placeholder = this.getAttribute("data-placeholder") || "Write a message...";
    input.setAttribute("aria-label", "Message");
    var sendBtn = document.createElement("button");
    sendBtn.type = "submit";
    sendBtn.className = "ic-send";
    sendBtn.textContent = "Send";

    input.addEventListener("keydown", function (ev) {
      if (ev.key === "Enter" && !ev.shiftKey) {
        ev.preventDefault();
        form.requestSubmit ? form.requestSubmit() : self._sendMessage();
      }
    });
    form.addEventListener("submit", function (ev) {
      ev.preventDefault();
      self._sendMessage();
    });
    form.appendChild(input);
    form.appendChild(sendBtn);

    panel.appendChild(header);
    panel.appendChild(messages);
    panel.appendChild(activity);
    panel.appendChild(form);

    var launcher = document.createElement("button");
    launcher.type = "button";
    launcher.className = "ic-launcher";
    launcher.setAttribute("aria-expanded", "false");
    launcher.textContent = this.getAttribute("data-launcher-label") || "Chat";
    launcher.addEventListener("click", function () {
      self._setOpen(!self._open);
    });

    root.appendChild(panel);
    root.appendChild(launcher);
    this._shadow.appendChild(root);

    this._panelEl = panel;
    this._launcherEl = launcher;
    this._messagesEl = messages;
    this._activityEl = activity;
    this._inputEl = input;
    this._sendBtn = sendBtn;
  };

  InstruktChatElement.prototype._setOpen = function (open) {
    this._open = !!open;
    if (this._panelEl) {
      this._panelEl.classList.toggle("ic-open", this._open);
    }
    if (this._launcherEl) {
      this._launcherEl.setAttribute("aria-expanded", this._open ? "true" : "false");
    }
    if (this._open && this._inputEl) {
      this._inputEl.focus();
    }
  };

  InstruktChatElement.prototype._appendMessage = function (wire) {
    if (!wire || typeof wire.seq !== "number") {
      return;
    }
    if (this._seenSeqs[wire.seq]) {
      return;
    }
    this._seenSeqs[wire.seq] = true;
    if (wire.seq > this._lastEventId) {
      this._lastEventId = wire.seq;
    }
    var author = wire.author === "visitor" ? "visitor" : wire.author === "notice" ? "notice" : "agent";
    var bubble = document.createElement("div");
    bubble.className = "ic-msg ic-msg-" + author;
    bubble.setAttribute("data-seq", String(wire.seq));
    if (Array.isArray(wire.ast) && wire.ast.length > 0) {
      renderBlockNodes(wire.ast, bubble, this._connectorOrigin);
    } else {
      bubble.textContent = String(wire.body || "");
    }
    this._messagesEl.appendChild(bubble);
    this._messagesEl.scrollTop = this._messagesEl.scrollHeight;
  };

  InstruktChatElement.prototype._handleActivity = function (act) {
    if (!act || typeof act !== "object") {
      return;
    }
    if (act.kind === "working") {
      this._setWorking(true);
      return;
    }
    if (act.kind === "idle") {
      this._setWorking(false);
      return;
    }
    if (act.kind === "tool_started") {
      this._setWorking(false);
      var key = String(act.turn_id || "") + ":" + String(act.step_id || "");
      var row = document.createElement("div");
      row.className = "ic-tool-row";
      var head = document.createElement("div");
      head.className = "ic-tool-head";
      head.textContent = String(act.tool_kind || "tool") + " " + String(act.tool_target || "") + " (running)";
      row.appendChild(head);
      this._toolRows[key] = row;
      this._activityEl.appendChild(row);
      return;
    }
    if (act.kind === "tool_completed") {
      var ckey = String(act.turn_id || "") + ":" + String(act.step_id || "");
      var existing = this._toolRows[ckey];
      if (!existing) {
        existing = document.createElement("div");
        existing.className = "ic-tool-row";
        this._toolRows[ckey] = existing;
        this._activityEl.appendChild(existing);
      }
      while (existing.firstChild) {
        existing.removeChild(existing.firstChild);
      }
      var chead = document.createElement("div");
      chead.className = "ic-tool-head";
      chead.textContent =
        String(act.tool_kind || "tool") +
        " " +
        String(act.tool_target || "") +
        " (" +
        String(act.outcome || act.decision || "done") +
        ")";
      existing.appendChild(chead);
      if (act.output_preview) {
        var out = document.createElement("div");
        out.className = "ic-tool-out";
        // Strictly textContent so tool output is never parsed as Markdown or HTML.
        out.textContent = String(act.output_preview);
        existing.appendChild(out);
      }
    }
  };

  InstruktChatElement.prototype._setWorking = function (active) {
    if (active) {
      if (!this._workingEl) {
        var el = document.createElement("div");
        el.className = "ic-working";
        el.textContent = "working\u2026";
        this._workingEl = el;
        this._activityEl.appendChild(el);
      }
    } else if (this._workingEl) {
      if (this._workingEl.parentNode) {
        this._workingEl.parentNode.removeChild(this._workingEl);
      }
      this._workingEl = null;
    }
  };

  InstruktChatElement.prototype._sendMessage = function () {
    var self = this;
    if (!this._endpoint || !this._inputEl) {
      return;
    }
    var text = this._inputEl.value.trim();
    if (!text) {
      return;
    }
    this._sendBtn.disabled = true;
    var headers = { "Content-Type": "application/json" };
    if (this._session && this._session.bearerToken) {
      headers.Authorization = "Bearer " + this._session.bearerToken;
    }
    var payload = JSON.stringify({ client_id: randomClientId(), text: text });
    window.fetch(this._endpoint + "/messages", {
      method: "POST",
      headers: headers,
      body: payload,
      credentials: "omit"
    }).then(function (resp) {
      if (!resp.ok) {
        throw new Error("HTTP " + resp.status);
      }
      return resp.json();
    }).then(function (data) {
      self._inputEl.value = "";
      var created = false;
      if (!self._session && data.bearer_token && data.conversation_id) {
        self._session = {
          conversationId: data.conversation_id,
          bearerToken: data.bearer_token
        };
        saveSession(self._endpoint, self._session);
        created = true;
      }
      if (data.message) {
        self._appendMessage(data.message);
      }
      if (created) {
        self._connectStream(0);
      }
    }).catch(function () {
      var errNotice = document.createElement("div");
      errNotice.className = "ic-msg ic-msg-notice";
      errNotice.textContent = "Could not send message. Please try again.";
      self._messagesEl.appendChild(errNotice);
    }).finally(function () {
      self._sendBtn.disabled = false;
    });
  };

  InstruktChatElement.prototype._stopStream = function () {
    if (this._reconnectTimer) {
      window.clearTimeout(this._reconnectTimer);
      this._reconnectTimer = null;
    }
    if (this._abort) {
      this._abort.abort();
      this._abort = null;
    }
  };

  InstruktChatElement.prototype._connectStream = function (attempt) {
    var self = this;
    if (!this._endpoint || !this._session || !this._session.bearerToken) {
      return;
    }
    this._stopStream();
    var controller = new AbortController();
    this._abort = controller;
    var lastId = this._lastEventId || 0;
    window.fetch(this._endpoint + "/stream", {
      method: "GET",
      headers: {
        Authorization: "Bearer " + this._session.bearerToken,
        "Last-Event-ID": String(lastId),
        Accept: "text/event-stream"
      },
      credentials: "omit",
      signal: controller.signal
    }).then(function (resp) {
      if (resp.status === 401 || resp.status === 403) {
        self._session = null;
        saveSession(self._endpoint, null);
        return;
      }
      if (!resp.ok || !resp.body) {
        throw new Error("Stream HTTP " + resp.status);
      }
      return self._readSseStream(resp.body.getReader());
    }).then(function () {
      if (!controller.signal.aborted && self._session) {
        self._scheduleReconnect(0);
      }
    }).catch(function () {
      if (!controller.signal.aborted && self._session) {
        self._scheduleReconnect(attempt + 1);
      }
    });
  };

  InstruktChatElement.prototype._scheduleReconnect = function (attempt) {
    var self = this;
    var delay = Math.min(15000, 1000 * Math.pow(2, Math.min(attempt, 4)));
    this._reconnectTimer = window.setTimeout(function () {
      self._connectStream(attempt);
    }, delay);
  };

  InstruktChatElement.prototype._readSseStream = function (reader) {
    var self = this;
    var decoder = new TextDecoder("utf-8");
    var buffer = "";
    var eventName = "message";
    var eventId = null;
    var dataLines = [];

    function dispatchEvent() {
      if (dataLines.length === 0) {
        eventName = "message";
        eventId = null;
        return;
      }
      var rawData = dataLines.join("\n");
      dataLines = [];
      try {
        var parsed = JSON.parse(rawData);
        if (eventName === "message") {
          self._appendMessage(parsed);
        } else if (eventName === "verified") {
          self._appendMessage({
            seq: parsed.seq,
            author: "notice",
            body: parsed.text || "Email verified.",
            ast: [],
            created_at: parsed.created_at || ""
          });
        } else if (eventName === "activity") {
          self._handleActivity(parsed);
        }
      } catch (_err) {
        // Ignore malformed frames.
      }
      if (eventId !== null) {
        var num = Number(eventId);
        if (Number.isFinite(num) && num > self._lastEventId) {
          self._lastEventId = num;
        }
      }
      eventName = "message";
      eventId = null;
    }

    function pump() {
      return reader.read().then(function (chunk) {
        if (chunk.done) {
          dispatchEvent();
          return;
        }
        buffer += decoder.decode(chunk.value, { stream: true });
        var lines = buffer.split(/\r?\n/);
        buffer = lines.pop() || "";
        for (var i = 0; i < lines.length; i++) {
          var line = lines[i];
          if (line === "") {
            dispatchEvent();
          } else if (line.charAt(0) === ":") {
            // Keepalive comment; ignore.
          } else if (line.indexOf("event:") === 0) {
            eventName = line.slice(6).trim();
          } else if (line.indexOf("id:") === 0) {
            eventId = line.slice(3).trim();
          } else if (line.indexOf("data:") === 0) {
            dataLines.push(line.slice(5).replace(/^ /, ""));
          }
        }
        return pump();
      });
    }

    return pump();
  };

  if (!window.customElements.get("instrukt-chat")) {
    window.customElements.define("instrukt-chat", InstruktChatElement);
  }

  function autoMount() {
    if (!CURRENT_SCRIPT) {
      return;
    }
    if ((CURRENT_SCRIPT.getAttribute("data-auto-mount") || "").toLowerCase() === "false") {
      return;
    }
    if (document.querySelector("instrukt-chat")) {
      return;
    }
    var el = document.createElement("instrukt-chat");
    var attrs = [
      "data-endpoint",
      "data-shape",
      "data-color",
      "data-theme",
      "data-accent",
      "data-radius",
      "data-line",
      "data-background",
      "data-text",
      "data-font",
      "data-position",
      "data-title",
      "data-placeholder",
      "data-launcher-label"
    ];
    for (var i = 0; i < attrs.length; i++) {
      var val = CURRENT_SCRIPT.getAttribute(attrs[i]);
      if (val !== null) {
        el.setAttribute(attrs[i], val);
      }
    }
    if (!el.getAttribute("data-endpoint")) {
      var derived = deriveBaseEndpoint("");
      if (derived) {
        el.setAttribute("data-endpoint", derived);
      }
    }
    if (document.body) {
      document.body.appendChild(el);
    }
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", autoMount, { once: true });
  } else {
    autoMount();
  }
})();
