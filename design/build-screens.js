// Builds the standalone penssh design screens in design/screens/.
// Each output file is self-contained HTML; this script only avoids copying the same CSS by hand.
// Edit the screens here, not in the HTML files, then run from the repo root:
//   node design/build-screens.js design/screens

var fs = require('fs');
var path = require('path');

var outDir = process.argv[2];

var LOGO_SVG = fs.readFileSync(path.join(__dirname, 'penssh-icon-pack', 'svg', 'penssh-icon-small.svg'), 'utf8');

/**
 * Returns the PenSSH logo (the small icon from penssh-icon-pack) inlined at a given size.
 * @param {number} size - width and height in points.
 * @returns {string} SVG markup.
 */
function logo(size) {
  return LOGO_SVG.replace('width="200" height="200"', 'width="' + size + '" height="' + size + '" aria-hidden="true"');
}

// ---------------------------------------------------------------- shared pieces

var ICONS = {
  upload: '<path d="M12 16V4M7 9l5-5 5 5M4 20h16"/>',
  download: '<path d="M12 4v12M7 11l5 5 5-5M4 20h16"/>',
  newfolder: '<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4l2 2h9A1.5 1.5 0 0 1 21 8.5v9A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5z"/><path d="M12 10v6M9 13h6"/>',
  folder: '<path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4l2 2h9A1.5 1.5 0 0 1 21 8.5v9A1.5 1.5 0 0 1 19.5 19h-15A1.5 1.5 0 0 1 3 17.5z"/>',
  file: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>',
  refresh: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>',
  terminal: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 9 3 3-3 3M13 15h4"/>',
  back: '<path d="M15 5l-7 7 7 7"/>',
  up: '<path d="M12 19V5M5 12l7-7 7 7"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>',
  chevron: '<path d="M6 9l6 6 6-6"/>',
  eye: '<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  x: '<path d="M6 6l12 12M18 6 6 18"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  server: '<rect x="3" y="4" width="18" height="7" rx="1.5"/><rect x="3" y="13" width="18" height="7" rx="1.5"/><path d="M7 7.5h.01M7 16.5h.01"/>',
  key: '<circle cx="8" cy="15" r="4"/><path d="M11 12l9-9M17 6l3 3M15 8l2 2"/>',
  settings: '<path d="M4 6h9M17 6h3M4 12h3M11 12h9M4 18h11M19 18h1"/><circle cx="15" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="17" cy="18" r="2"/>',
  lock: '<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>',
  unlock: '<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 7.5-2"/>',
  gear: '<path d="M9.9 5.1L10.4 2.1H13.6L14.1 5.1L15.4 5.6L17.9 3.9L20.1 6.1L18.4 8.6L18.9 9.9L21.9 10.4V13.6L18.9 14.1L18.4 15.4L20.1 17.9L17.9 20.1L15.4 18.4L14.1 18.9L13.6 21.9H10.4L9.9 18.9L8.6 18.4L6.1 20.1L3.9 17.9L5.6 15.4L5.1 14.1L2.1 13.6V10.4L5.1 9.9L5.6 8.6L3.9 6.1L6.1 3.9L8.6 5.6Z"/><circle cx="12" cy="12" r="3"/>',
  import: '<path d="M12 3v12M7 10l5 5 5-5M5 21h14"/>',
  warn: '<path d="M12 3 2 20h20z"/><path d="M12 10v4M12 17h.01"/>',
  shield: '<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z"/>',
  check: '<path d="M5 12l5 5 9-10"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M4 16V4h12"/>',
  plug: '<path d="M9 3v5M15 3v5M7 8h10v4a5 5 0 0 1-10 0zM12 17v4"/>',
  arrowRight: '<path d="M5 12h14M13 6l6 6-6 6"/>',
  retry: '<path d="M4 12a8 8 0 1 0 2.3-5.7M4 4v5h5"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5h.01"/>',
  bookmark: '<path d="M6 3h12v18l-6-4.5L6 21z"/>',
  pause: '<path d="M9 5v14M15 5v14"/>',
  play: '<path d="M7 4l13 8-13 8z"/>',
  // Milestone 12: compress and extract (a box with a lid).
  archive: '<rect x="3" y="4" width="18" height="5" rx="1"/><path d="M5 9v10a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9M10 13h4"/>',
  // Milestone 13: cut (scissors) and paste (a clipboard).
  cut: '<circle cx="6" cy="18" r="3"/><circle cx="18" cy="18" r="3"/><path d="M8.2 15.8 19 4M15.8 15.8 5 4"/>',
  paste: '<rect x="5" y="4" width="14" height="17" rx="2"/><path d="M9 4V3h6v1M9 10h6M9 14h4"/>'
};

/**
 * Returns an inline SVG icon drawn with 2 px strokes.
 * @param {string} name - key in ICONS.
 * @param {number} size - width and height in points (default 16).
 * @param {string} colour - stroke colour (default currentColor).
 * @returns {string} SVG markup.
 */
function icon(name, size, colour) {
  var s = size || 16;
  var c = colour || 'currentColor';
  return '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="' + c +
    '" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + ICONS[name] + '</svg>';
}

var BASE_CSS = [
  "@font-face{font-family:'Noto Sans';src:url('../../crates/app/assets/fonts/NotoSans-Regular.ttf') format('truetype');font-weight:400 500}",
  "@font-face{font-family:'Noto Sans';src:url('../../crates/app/assets/fonts/NotoSans-SemiBold.ttf') format('truetype');font-weight:600 800}",
  "@font-face{font-family:'Noto Sans Mono';src:url('../../crates/app/assets/fonts/NotoSansMono-Regular.ttf') format('truetype')}",
  "",
  "body{margin:0;font:13px 'Noto Sans',sans-serif;color:#2B2B28;background:#FCFBF8;overflow:hidden}",
  "svg{flex:none}",
  ".mono{font-family:'Noto Sans Mono',monospace}",
  ".btn{display:inline-flex;align-items:center;gap:6px;height:32px;padding:0 12px;border:1.5px solid #B5B5AF;border-radius:7px;background:#FFFFFF;color:#2B2B28;font:500 13px 'Noto Sans',sans-serif;white-space:nowrap;box-sizing:border-box}",
  ".btn-p{background:#2E54B8;border-color:#2E54B8;color:#FFFFFF}",
  ".btn-d{background:#FFFFFF;border-color:#E9C4BE;color:#A3301F}",
  ".btn-dp{background:#A3301F;border-color:#A3301F;color:#FFFFFF}",
  ".btn-s{height:28px;padding:0 9px}",
  ".btn-t{height:24px;padding:0 8px;font-size:12px;border-radius:6px}",
  ".btn-i{width:28px;padding:0;justify-content:center}",
  ".btn-on{background:#E8EEFB;border-color:#2E54B8;color:#1E3A7B}",
  ".btn-off{color:#A3A39D;border-color:#D9D8D1}",
  ".dot{width:8px;height:8px;border-radius:50%;display:inline-block;flex:none}",
  ".sep{width:1px;height:20px;background:#E7E6E0;margin:0 4px}",
  ".chip{display:inline-flex;align-items:center;gap:5px;height:22px;padding:0 7px;border-radius:5px;background:#EFEEE8;color:#4E4E4A;font-size:12px;white-space:nowrap}",
  ".chip-ok{background:#E6F1EA;color:#267A4A}",
  ".chip-warn{background:#FBF1D9;color:#7A5200}",
  ".chip-p{background:#E8EEFB;color:#1E3A7B}",
  ".input{display:flex;align-items:center;gap:6px;height:32px;padding:0 10px;border:1px solid #B5B5AF;border-radius:6px;background:#FFFFFF;box-sizing:border-box;font-size:13px;min-width:0}",
  ".input.focus{border:1.5px solid #2E54B8;box-shadow:0 0 0 3px #E8EEFB}",
  ".ph{color:#A3A39D}",
  ".muted{color:#6B6B66}",
  ".small{font-size:12px}",
  ".hatch{background-image:repeating-linear-gradient(-45deg,#D9D8D1 0 1px,transparent 1px 7px)}",
  ".empty{display:flex;align-items:center;justify-content:center;color:#6B6B66;font-size:13px;border-radius:7px}",
  ".empty span{background:#FFFFFF;padding:4px 10px;border-radius:5px}",
  ".seg{display:flex;border:1.5px solid #B5B5AF;border-radius:7px;overflow:hidden;height:28px;box-sizing:border-box}",
  ".seg span{display:flex;align-items:center;gap:6px;padding:0 11px;font-size:13px;background:#FFFFFF}",
  ".seg span + span{border-left:1px solid #E7E6E0}",
  ".seg .on{background:#2E54B8;color:#FFFFFF}",
  ".seg .count{padding:0;background:none;border:0;font-size:11px}",
  ".scrim{position:absolute;inset:0;background:rgba(43,43,40,0.32);display:flex;align-items:center;justify-content:center;z-index:5}",
  ".dialog{width:460px;max-height:600px;background:#FFFFFF;border-radius:12px;box-shadow:0 18px 48px rgba(43,43,40,.24);display:flex;flex-direction:column;overflow:hidden}",
  ".dialog h2{margin:0;font-size:18px;font-weight:600;line-height:1.3}",
  ".dlg-head{display:flex;align-items:flex-start;gap:12px;padding:20px 20px 4px}",
  ".dlg-body{padding:12px 20px 4px;display:flex;flex-direction:column;gap:12px;overflow:auto;min-height:0}",
  ".dlg-foot{display:flex;align-items:center;gap:8px;padding:16px 20px 20px}",
  ".field{display:flex;flex-direction:column;gap:5px}",
  ".field > label{font-size:12px;font-weight:500;color:#4E4E4A}",
  ".hint{font-size:12px;color:#6B6B66}",
  ".check{display:flex;align-items:center;gap:8px;font-size:13px}",
  ".box{width:16px;height:16px;border:1.5px solid #B5B5AF;border-radius:4px;box-sizing:border-box;display:flex;align-items:center;justify-content:center;background:#FFFFFF;flex:none}",
  ".box.on{background:#2E54B8;border-color:#2E54B8;color:#FFFFFF}",
  ".radio{width:16px;height:16px;border:1.5px solid #B5B5AF;border-radius:50%;box-sizing:border-box;flex:none;background:#FFFFFF}",
  ".radio.on{border:5px solid #2E54B8}",
  ".code{font:12px 'Noto Sans Mono',monospace;background:#F5F4EF;border-radius:6px;padding:8px 10px;word-break:break-all}",
  ".note{display:flex;gap:10px;align-items:flex-start;padding:10px 12px;border-radius:8px;font-size:13px}",
  ".note-warn{background:#FBF1D9;color:#7A5200}",
  ".note-err{background:#FBEAE7;color:#A3301F;border:1px solid #E9C4BE}",
  ".note-info{background:#F5F4EF;color:#4E4E4A}",
  ".note-ok{background:#E6F1EA;color:#267A4A}",
  ".menu{position:absolute;width:220px;background:#FFFFFF;border:1px solid #E7E6E0;border-radius:10px;padding:6px;box-shadow:0 10px 28px rgba(43,43,40,.16);font-size:13px;z-index:4;box-sizing:border-box}",
  ".mi{display:flex;align-items:center;gap:10px;height:30px;padding:0 10px;border-radius:7px;color:#2B2B28}",
  ".mi.hov{background:#EFEEE8}",
  ".mi .k{margin-left:auto;font-size:11px;color:#6B6B66}",
  ".mi.danger{color:#A3301F}",
  ".msep{height:1px;background:#EFEEE8;margin:5px 0}"
].join('\n');

/**
 * Wraps a screen body into a complete standalone HTML file.
 * @param {object} screen - number, title, size [w, h], description, css, body.
 * @returns {string} the HTML file.
 */
function page(screen) {
  var w = screen.size[0];
  var h = screen.size[1];
  return '<!doctype html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n' +
    '<meta name="penssh-screen" content="' + screen.number + '">\n' +
    '<meta name="penssh-size" content="' + w + 'x' + h + '">\n' +
    '<title>' + screen.number + ' ' + screen.title + '</title>\n' +
    '<!-- penssh design screen ' + screen.number + ': ' + screen.description + '\n' +
    '     Size ' + w + 'x' + h + ' logical points (the window\'s client area, without the Windows title bar).\n' +
    '     Values come from design/tokens.json. The spec text wins over this file. -->\n' +
    '<style>\n' + BASE_CSS + '\n' +
    'html,body{width:' + w + 'px;height:' + h + 'px}\n' +
    (screen.css || '') + '\n</style>\n</head>\n<body>\n' + screen.body + '\n</body>\n</html>\n';
}

// ---------------------------------------------------------------- SFTP window

var SFTP_CSS = [
  ".window{position:relative;width:1100px;height:640px;display:flex;flex-direction:column}",
  ".statusbar{height:28px;flex:none;display:flex;align-items:center;gap:8px;padding:0 12px;background:#FFFFFF;border-top:1px solid #E7E6E0}",
  ".status{display:flex;align-items:center;gap:6px;font-size:12px;color:#6B6B66;white-space:nowrap}",
  ".banner{display:flex;align-items:center;gap:10px;margin:12px 12px 0;padding:8px 8px 8px 12px;border-radius:8px;font-size:13px}",
  ".panes{flex:1;min-height:0;display:flex;gap:12px;padding:12px 12px 0}",
  ".pane{position:relative;flex:1;min-width:0;display:flex;flex-direction:column;background:#FFFFFF;border:1px solid #E7E6E0;border-radius:10px;overflow:hidden}",
  ".pane-head{display:flex;flex-direction:column;gap:6px;padding:8px}",
  ".pane-tools{display:flex;align-items:center;gap:6px}",
  ".drive{display:inline-flex;align-items:center;gap:4px;height:28px;padding:0 6px 0 8px;border:1.5px solid #B5B5AF;border-radius:7px;font-weight:500;box-sizing:border-box}",
  ".path{min-width:0;height:28px;display:flex;align-items:center;gap:2px;padding:0 8px;border:1px solid #B5B5AF;border-radius:6px;background:#FFFFFF;font:12px 'Noto Sans Mono',monospace;white-space:nowrap;overflow:hidden;box-sizing:border-box}",
  ".path a{color:#2B2B28;text-decoration:none;padding:1px 3px;border-radius:4px}",
  ".path .slash{color:#A3A39D}",
  ".filter{display:flex;align-items:center;gap:6px;width:180px;height:28px;padding:0 8px;border:1px solid #B5B5AF;border-radius:6px;color:#6B6B66;font-size:12px;box-sizing:border-box}",
  ".cols,.row{display:grid;grid-template-columns:minmax(0,1fr) 84px 124px;gap:10px;align-items:center;padding:0 12px}",
  ".cols{height:30px;background:#F5F4EF;font-size:12px;color:#6B6B66;font-weight:500}",
  ".cols .sorted{color:#2B2B28}",
  ".list{flex:1;min-height:0;overflow:hidden}",
  ".row{height:22px;border-top:1px solid #EFEEE8}",
  ".row.sel{background:#E8EEFB}",
  ".row.sel .nm{color:#1E3A7B}",
  // The keyboard cursor row; in the pane without the keyboard the selection and cursor are grey.
  ".row.cur{box-shadow:inset 0 0 0 1px #2E54B8;border-radius:2px}",
  ".row.off.sel{background:#E8E7E1}",
  ".row.off.sel .nm{color:#4E4E4A}",
  ".row.off.cur{box-shadow:inset 0 0 0 1px #C9C8C1}",
  ".nm{display:flex;align-items:center;gap:8px;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-weight:500}",
  ".nm .ic{display:flex;color:#6B6B66}",
  ".nm .ic.folder{color:#2E54B8}",
  ".row .mu{font-size:12px;color:#6B6B66;white-space:nowrap}",
  ".row.hidden .nm{color:#6B6B66;font-weight:400}",
  ".foot{height:28px;display:flex;align-items:center;gap:6px;padding:0 12px;font-size:12px;color:#6B6B66;border-top:1px solid #E7E6E0;background:#FCFBF8}",
  ".pane.dim .list,.pane.dim .cols,.pane.dim .pane-head{opacity:.45}",
  ".pane-cover{position:absolute;left:0;right:0;top:46px;bottom:28px;display:flex;align-items:center;justify-content:center;flex-direction:column;gap:10px}",
  ".bottom{height:170px;flex:none;margin:12px;background:#FFFFFF;border:1px solid #E7E6E0;border-radius:10px;display:flex;flex-direction:column;overflow:hidden}",
  ".tabs{display:flex;align-items:center;gap:10px;padding:8px 10px;border-bottom:1px solid #EFEEE8}",
  ".bottom .empty{flex:1;margin:10px}",
  ".vgrip{height:0;flex:none;position:relative}",
  ".vgrip i{position:absolute;left:50%;top:4px;width:40px;height:4px;margin-left:-20px;border-radius:2px;background:#C9C8C1}",
  ".qlist{flex:1;min-height:0;overflow:hidden;position:relative}",
  ".qlist .follow{position:absolute;right:148px;bottom:6px}",
  ".job{display:grid;grid-template-columns:18px minmax(0,1fr) 150px 64px 74px 60px 64px;gap:10px;align-items:center;height:30px;padding:0 12px;font-size:13px;border-top:1px solid #EFEEE8}",
  ".job:first-child{border-top:0}",
  ".job .nm2{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
  ".job .mu{font-size:12px;color:#6B6B66;white-space:nowrap}",
  ".bar{height:6px;border-radius:3px;background:#EFEEE8;overflow:hidden}",
  ".bar i{display:block;height:100%;background:#2E54B8}",
  ".bar.ok i{background:#267A4A}",
  ".bar.err i{background:#C2372B}",
  ".bar.stop i{background:#B5B5AF}",
  // While files are counted a segment slides along the bar (tokens busy_bar); drawn at mid-way.
  ".bar.busy i{width:30%;margin-left:35%}",
  ".job.failed{background:#FDF7F6}",
  ".log{flex:1;min-height:0;margin:8px;border-radius:7px;background:#2B2B28;color:#E7E6E0;font:12px/20px 'Noto Sans Mono',monospace;padding:6px 10px;overflow:hidden;white-space:nowrap}",
  ".log .t{color:#A3A39D}",
  ".log .w{color:#E3AE34}",
  ".log .e{color:#F0A194}",
  ".spin{width:16px;height:16px;border:2px solid #E8EEFB;border-top-color:#2E54B8;border-radius:50%;box-sizing:border-box}",
  // The remote pane has the Permissions and Owner columns on every SFTP screen (milestone 9).
  ".pane.rights .cols,.pane.rights .row{grid-template-columns:minmax(0,1fr) 72px 116px 72px 64px}",
  ".row .owner{overflow:hidden;text-overflow:ellipsis}"
].join('\n');

// Milestone 9: the Permissions and Owner columns and the Permissions dialog.
var RIGHTS_CSS = [
  ".pgrid{display:grid;grid-template-columns:minmax(0,1fr) 64px 64px 64px;gap:8px 0;align-items:center}",
  ".pgrid .h{font-size:12px;color:#6B6B66;text-align:center}",
  ".pgrid .c{display:flex;justify-content:center}",
  ".box.mixed{border-color:#2E54B8}",
  ".box.mixed i{display:block;width:8px;height:2px;border-radius:1px;background:#2E54B8}"
].join('\n');

/**
 * Builds one file row of a pane.
 * @param {Array} row - [kind, name, size, modified, extra class, link target].
 * @returns {string} HTML of the row.
 */
function fileRow(row) {
  var kind = row[0];
  var cls = 'row' + (row[4] ? ' ' + row[4] : '');
  var iconClass = kind === 'folder' ? 'ic folder' : 'ic';
  var target = row[5] ? ' <span class="mu" style="font-weight:400">→ ' + row[5] + '</span>' : '';
  return '<div class="' + cls + '"><span class="nm"><span class="' + iconClass + '">' + icon(kind) + '</span>' + row[1] + target +
    '</span><span class="mu">' + row[2] + '</span><span class="mu">' + row[3] + '</span></div>';
}

// Permissions and owner of the remote rows (milestone 9), by name.
var REMOTE_RIGHTS = {
  'html': ['rwxr-xr-x', 'deploy'],
  'logs': ['rwxr-x---', 'deploy'],
  'uploads': ['rwxrwxr-x', 'www-data'],
  'current': ['rwxrwxrwx', 'deploy'],
  '.env': ['rw-------', 'deploy'],
  'composer.json': ['rw-r--r--', 'deploy'],
  'index.php': ['rw-r--r--', 'deploy'],
  'robots.txt': ['rw-r--r--', 'root']
};

/**
 * Builds one remote row with the Permissions and Owner columns (milestone 9).
 * @param {Array} row - as fileRow.
 * @returns {string} HTML of the row.
 */
function rightsRow(row) {
  var rights = REMOTE_RIGHTS[row[1]] || ['', ''];
  var html = fileRow(row);
  return html.slice(0, -6) + '<span class="mu mono">' + rights[0] + '</span><span class="mu owner">' + rights[1] + '</span></div>';
}

var LOCAL_ROWS = [
  ['folder', 'Holiday', '', '2026-12-01 09:14'],
  ['folder', 'Screenshots', '', '2026-11-28 17:02'],
  ['file', 'IMG_20261124_181502.jpg', '4.7 MB', '2026-11-24 18:15'],
  ['file', 'IMG_20261124_181530.jpg', '5.1 MB', '2026-11-24 18:15', 'sel'],
  ['file', 'IMG_20261124_181611.jpg', '4.9 MB', '2026-11-24 18:16', 'sel'],
  ['file', 'IMG_20261124_181744.jpg', '5.3 MB', '2026-11-24 18:17', 'sel'],
  ['file', 'IMG_20261124_182015.jpg', '4.6 MB', '2026-11-24 18:20'],
  ['file', 'IMG_20261124_182240.jpg', '5.0 MB', '2026-11-24 18:22'],
  ['file', 'VID_20261124_183001.mp4', '212.4 MB', '2026-11-24 18:31']
];

var REMOTE_ROWS = [
  ['folder', 'html', '', '2026-12-05 11:20'],
  ['folder', 'logs', '', '2026-12-09 07:59'],
  ['folder', 'uploads', '', '2026-12-08 23:14'],
  ['link', 'current', '', '2026-12-05 11:21', '', 'releases/42'],
  ['file', '.env', '612 B', '2026-11-30 10:02', 'hidden'],
  ['file', 'composer.json', '2.1 KB', '2026-11-18 15:44'],
  ['file', 'index.php', '418 B', '2026-11-02 09:12'],
  ['file', 'robots.txt', '68 B', '2026-08-02 12:00']
];

/**
 * Builds a whole SFTP window.
 * @param {object} o - state: status ('connected', 'connecting', 'disconnected'), bottom ('empty',
 *   'queue', 'log'), banner (HTML or ''), overlay (HTML drawn above everything or ''), queue
 *   (optional jobs and summary for queuePanel), remoteRows and remoteFoot (optional: a remote
 *   pane with other rows or another footer), rights (milestone 9: the remote pane has the
 *   Permissions and Owner columns; on unless false), bookmarks (milestone 9: both panes have the
 *   Bookmarks button, on unless false; 'remote' draws the remote one pressed), remotePath
 *   (optional HTML replacing the remote address bar), remoteOverlay (optional HTML drawn inside
 *   the remote pane, over its list), localRows (optional: the local pane with other rows).
 * @returns {string} HTML of the window.
 */
function sftpWindow(o) {
  if (o.rights === undefined) {
    o.rights = true;
  }
  if (o.bookmarks === undefined) {
    o.bookmarks = true;
  }
  var connected = o.status === 'connected';
  var remoteOff = connected ? '' : ' btn-off';
  var statusHtml;
  if (o.status === 'connected') {
    statusHtml = '<span class="dot" style="background:#267A4A"></span>Connected · <span class="mono">deploy@web-01.example.com:22</span>';
  } else if (o.status === 'connecting') {
    statusHtml = '<span class="dot" style="background:#E3AE34"></span>Connecting to <span class="mono">deploy@web-01.example.com:22</span>…';
  } else if (o.status === 'reconnecting') {
    statusHtml = '<span class="dot" style="background:#E3AE34"></span><span style="color:#7A5200">Reconnecting</span> ·<span class="mono">deploy@web-01.example.com:22</span>';
  } else if (o.status === 'failed') {
    statusHtml = '<span class="dot" style="background:#C2372B"></span><span style="color:#A3301F">Not connected</span> ·<span class="mono">deploy@web-01.example.com:22</span>';
  } else {
    statusHtml = '<span class="dot" style="background:#C2372B"></span><span style="color:#A3301F">Disconnected</span> ·<span class="mono">deploy@web-01.example.com:22</span>';
  }

  // The connection status sits at the right of a thin status bar at the bottom of the window
  // (owner, 2026-12-14; the window had a toolbar holding only the status before).
  // Milestone 13: what waits on the clipboard sits at the left, with a button that empties it.
  var clipboardHtml = '';
  if (o.clipboard) {
    clipboardHtml = '<span class="status">' + icon(o.clipboard.kind === 'cut' ? 'cut' : 'copy', 14, '#6B6B66') +
      o.clipboard.text + '</span>' +
      '<span class="btn btn-s btn-i" aria-label="Clear the clipboard" title="Clear the clipboard">' + icon('x', 14) + '</span>';
  }
  var statusBar = '<div class="statusbar">' + clipboardHtml +
    '<span style="flex:1"></span><span class="status">' + statusHtml + '</span></div>';

  // New folder, Delete, Refresh and Open terminal here act on the pane they sit in.
  var paneActions = '<span class="btn btn-s btn-i" aria-label="New folder" title="New folder">' + icon('newfolder') + '</span>' +
    '<span class="btn btn-s btn-i" aria-label="Delete" title="Delete">' + icon('trash') + '</span>' +
    '<span class="btn btn-s btn-i" aria-label="Refresh" title="Refresh">' + icon('refresh') + '</span>';
  var localTerminal = '<span class="btn btn-s btn-i" aria-label="Open terminal here" title="Open Windows Terminal in this folder">' + icon('terminal') + '</span>';
  // The remote one needs a folder: off before the first listing (connecting, or never connected).
  var remoteTerminalOff = o.status === 'connecting' || o.status === 'failed' ? ' btn-off' : '';
  var remoteTerminal = '<span class="btn btn-s btn-i' + remoteTerminalOff + '" aria-label="Open terminal here" title="Open an SSH terminal in this folder">' + icon('terminal') + '</span>';

  var localRows = (o.localRows || LOCAL_ROWS).map(fileRow).join('');
  var localPane = '<section class="pane" aria-label="Local"><div class="pane-head"><div class="pane-tools">' +
    '<span class="btn btn-s btn-i" aria-label="Back">' + icon('back') + '</span>' +
    '<span class="btn btn-s btn-i" aria-label="Up">' + icon('up') + '</span>' +
    (o.bookmarks ? '<span class="btn btn-s btn-i" aria-label="Bookmarks">' + icon('bookmark') + '</span>' : '') +
    '<span class="drive" aria-label="Drive">D:' + icon('chevron', 14, '#6B6B66') + '</span>' +
    '<span class="sep"></span>' +
    '<span class="btn btn-s btn-i' + (connected ? ' btn-p' : ' btn-off') + '" aria-label="Upload" title="Upload">' + icon('upload') + '</span>' +
    paneActions + localTerminal + '<span style="flex:1"></span>' + '<label class="filter">' + icon('search', 14) + 'Filter</label></div>' +
    '<div class="path"><a>D:</a><span class="slash">\\</span><a>Photos</a><span class="slash">\\</span><a>2026</a></div></div>' +
    '<div class="cols"><span class="sorted">Name ↑</span><span>Size</span><span>Modified</span></div>' +
    '<div class="list">' + localRows + '</div><div class="foot">10,512 items · 3 selected (15.3 MB)</div></section>';

  var remoteBody;
  var remoteFoot;
  var remoteClass = 'pane';
  if (o.status === 'connected') {
    remoteBody = (o.remoteRows || REMOTE_ROWS).map(o.rights ? rightsRow : fileRow).join('');
    remoteFoot = o.remoteFoot || '12 items';
  } else if (o.status === 'connecting') {
    remoteBody = '';
    remoteFoot = '';
  } else if (o.status === 'failed') {
    remoteBody = '';
    remoteFoot = '';
    remoteClass = 'pane dim';
  } else {
    remoteBody = REMOTE_ROWS.map(o.rights ? rightsRow : fileRow).join('');
    remoteFoot = '12 items · as of 12:41';
    remoteClass = 'pane dim';
  }
  var cover = '';
  if (o.status === 'connecting') {
    cover = '<div class="pane-cover"><div class="spin"></div><div class="muted">Connecting…</div></div>';
  }
  if (o.rights) {
    remoteClass += ' rights';
  }
  var remoteBookmarks = '';
  if (o.bookmarks) {
    remoteBookmarks = '<span class="btn btn-s btn-i' + (o.bookmarks === 'remote' ? ' btn-on' : '') + '" aria-label="Bookmarks">' + icon('bookmark') + '</span>';
  }
  var remoteCols = '<span class="sorted">Name ↑</span><span>Size</span><span>Modified</span>' +
    (o.rights ? '<span>Permissions</span><span>Owner</span>' : '');
  var remotePane = '<section class="' + remoteClass + '" aria-label="Remote"><div class="pane-head"><div class="pane-tools">' +
    '<span class="btn btn-s btn-i" aria-label="Back">' + icon('back') + '</span>' +
    '<span class="btn btn-s btn-i" aria-label="Up">' + icon('up') + '</span>' + remoteBookmarks +
    '<span class="btn btn-s btn-i btn-on" aria-label="Hidden files shown">' + icon('eye') + '</span>' +
    '<span class="sep"></span>' +
    '<span class="btn btn-s btn-i' + remoteOff + '" aria-label="Download" title="Download">' + icon('download') + '</span>' +
    paneActions + remoteTerminal + '<span style="flex:1"></span>' + '<label class="filter">' + icon('search', 14) + 'Filter</label></div>' +
    (o.remotePath || '<div class="path"><a>/</a><a>var</a><span class="slash">/</span><a>www</a><span class="slash">/</span><a>shop</a></div>') + '</div>' +
    '<div class="cols">' + remoteCols + '</div>' +
    '<div class="list">' + remoteBody + '</div>' + cover + '<div class="foot">' + remoteFoot + '</div>' +
    (o.remoteOverlay || '') + '</section>';

  var bottom;
  if (o.bottom === 'queue') {
    bottom = queuePanel(o.queue);
    if (o.status === 'disconnected' || o.status === 'reconnecting') {
      bottom = bottom.split('% · 14.6 MB/s').join('% · paused')
        .split('<span class="mu">3.2 MB/s</span><span class="mu" style="color:#6B6B66">1 s</span>').join('<span class="mu"></span><span class="mu" style="color:#7A5200">Paused</span>')
        .split('<span class="mu">11.4 MB/s</span><span class="mu" style="color:#6B6B66">37 s</span>').join('<span class="mu"></span><span class="mu" style="color:#7A5200">Paused</span>');
    }
  } else if (o.bottom === 'log') {
    bottom = logPanel();
  } else {
    bottom = '<div class="bottom"><div class="tabs">' +
      '<div class="seg" role="tablist" aria-label="Bottom panel"><span class="on" role="tab" aria-selected="true">Queue</span><span role="tab" aria-selected="false">Log</span></div>' +
      '<span style="flex:1"></span><span class="btn btn-s btn-off">Clear finished</span></div>' +
      '<div class="empty hatch"><span>No transfers. Drag files between the panes, or use Upload and Download.</span></div></div>';
  }

  return '<div class="window">' + (o.banner || '') + '<div class="panes">' + localPane + remotePane + '</div>' +
    '<div class="vgrip" title="Drag to resize the panel, double-click to reset"><i></i></div>' + bottom + statusBar + (o.overlay || '') + '</div>';
}

/**
 * Builds the bottom panel with the Queue tab full of transfers.
 * @param {object} q - optional: jobs (each [state, name, progress, size, speed, status, action,
 *   note, icon]; state 'ok', 'run', 'err', 'wait' or 'edit'; progress null (hatched) or 'busy'
 *   (counting); an action that starts with '<' is
 *   drawn as given), summary (HTML after the tabs), buttons (HTML of the header buttons).
 *   follow (true draws the Follow button of a list that does not follow the work).
 *   Without it the panel of screen 2.1b is drawn.
 * @returns {string} HTML of the panel.
 */
function queuePanel(q) {
  var o = q || {};
  var jobs = o.jobs || [
    ['ok', 'IMG_20261124_181530.jpg', 1.0, '5.1 MB', '', 'Done', ''],
    ['run', 'IMG_20261124_181611.jpg', 0.64, '4.9 MB', '3.2 MB/s', '1 s', 'Cancel'],
    ['run', 'Holiday/ (37 of 128 files, tar stream)', 0.31, '612 MB', '11.4 MB/s', '37 s', 'Cancel'],
    ['err', 'IMG_20261124_181744.jpg', 0.12, '5.3 MB', '', 'Failed', 'Retry', 'Permission denied (uploads/ is read-only)'],
    ['wait', 'VID_20261124_183001.mp4', 0, '212.4 MB', '', 'Waiting', 'Cancel']
  ];
  var summary = o.summary || '39 of 132 files · 1 failed · <span style="display:inline-block;width:90px" class="bar"><i style="width:30%"></i></span> 30 % · 14.6 MB/s';
  var rows = '';
  for (var i = 0; i < jobs.length; i++) {
    var j = jobs[i];
    // 'stop' is a cancelled delete row (milestone 16): grey bar, muted status, no button.
    var barClass = (j[0] === 'ok' || j[0] === 'edit') ? 'bar ok' : (j[0] === 'err' ? 'bar err' : (j[0] === 'stop' ? 'bar stop' : 'bar'));
    var stateColour = j[0] === 'ok' ? '#267A4A' : (j[0] === 'err' ? '#A3301F' : '#6B6B66');
    var action = '';
    if (j[6] && j[6].charAt(0) === '<') {
      action = j[6];
    } else if (j[6]) {
      action = '<span class="btn btn-t">' + j[6] + '</span>';
    }
    var noteColour = j[0] === 'err' ? '#A3301F' : '#6B6B66';
    var note = j[7] ? ' <span class="small" style="color:' + noteColour + '">· ' + j[7] + '</span>' : '';
    rows += '<div class="job' + (j[0] === 'err' ? ' failed' : '') + '"><span style="display:flex;color:#6B6B66">' + icon(j[8] || 'upload') + '</span>' +
      '<span class="nm2">' + j[1] + note + '</span>' +
      // A progress of null is a hatched bar: the end is not known (milestone 12, remote extract).
      // 'busy' is the sliding bar of a row whose files are being counted.
      (j[2] === null ? '<span class="bar hatch"></span>' : j[2] === 'busy' ? '<span class="bar busy"><i></i></span>' :
        '<span class="' + barClass + '"><i style="width:' + Math.round(j[2] * 100) + '%"></i></span>') +
      '<span class="mu">' + j[3] + '</span><span class="mu">' + j[4] + '</span>' +
      '<span class="mu" style="color:' + stateColour + '">' + j[5] + '</span><span style="display:flex;justify-content:flex-end">' + action + '</span></div>';
  }
  return '<div class="bottom"><div class="tabs">' +
    '<div class="seg" role="tablist" aria-label="Bottom panel"><span class="on" role="tab" aria-selected="true">Queue <span class="count" style="color:#E8EEFB">' + jobs.length + '</span></span><span role="tab" aria-selected="false">Log</span></div>' +
    '<span class="small muted" style="display:flex;align-items:center;gap:8px">' + summary + '</span>' +
    '<span style="flex:1"></span>' + (o.buttons || '<span class="btn btn-s">Retry failed</span><span class="btn btn-s">Clear finished</span>') + '</div>' +
    '<div class="qlist">' + rows +
    (o.follow ? '<span class="btn btn-t follow" title="Scroll to the work in progress">Follow</span>' : '') + '</div></div>';
}

/**
 * Builds the bottom panel with the Log tab.
 * @returns {string} HTML of the panel.
 */
function logPanel() {
  var lines = [
    ['12:40:02', '', 'Connecting to web-01.example.com:22 (via ProxyJump bastion.example.com)'],
    ['12:40:03', '', 'Host key ED25519 SHA256:q3Vt…X9w matches ~/.ssh/known_hosts'],
    ['12:40:03', '', 'Authenticated as deploy with key servers_ed25519 (built-in agent)'],
    ['12:40:04', '', 'SFTP ready, home /home/deploy, tar found on the server'],
    ['12:41:10', '', 'Upload 3 files to /var/www/shop/uploads'],
    ['12:41:12', 'w', 'IMG_20261124_181744.jpg: Permission denied, will not retry'],
    ['12:41:15', '', 'Upload Holiday/ as a tar stream (128 files, 612 MB)']
  ];
  var html = '';
  for (var i = 0; i < lines.length; i++) {
    var cls = lines[i][1] ? ' class="' + lines[i][1] + '"' : '';
    html += '<div><span class="t">' + lines[i][0] + '</span>  <span' + cls + '>' + lines[i][2] + '</span></div>';
  }
  return '<div class="bottom"><div class="tabs">' +
    '<div class="seg" role="tablist" aria-label="Bottom panel"><span role="tab" aria-selected="false">Queue <span class="count" style="color:#6B6B66">5</span></span><span class="on" role="tab" aria-selected="true">Log</span></div>' +
    '<span style="flex:1"></span><span class="btn btn-s">' + icon('copy') + 'Copy</span><span class="btn btn-s">Clear</span></div>' +
    '<div class="log">' + html + '</div></div>';
}

/**
 * Wraps dialog parts in a scrim and a dialog box.
 * @param {object} d - icon (HTML), iconBg, title, subtitle, body, foot, width.
 * @returns {string} HTML of the overlay.
 */
function dialog(d) {
  var badgeSize = d.iconBg === 'transparent' ? 'auto' : '36px';
  var badge = d.icon ? '<div style="width:' + badgeSize + ';height:' + badgeSize + ';border-radius:9px;display:flex;align-items:center;justify-content:center;flex:none;background:' + d.iconBg + '">' + d.icon + '</div>' : '';
  var width = d.width ? ' style="width:' + d.width + 'px"' : '';
  return '<div class="scrim"><div class="dialog" role="dialog" aria-label="' + d.title + '"' + width + '>' +
    '<div class="dlg-head">' + badge + '<div style="flex:1;min-width:0"><h2>' + d.title + '</h2>' +
    (d.subtitle ? '<div class="muted" style="margin-top:2px">' + d.subtitle + '</div>' : '') + '</div></div>' +
    '<div class="dlg-body">' + d.body + '</div><div class="dlg-foot">' + d.foot + '</div></div></div>';
}

// ---------------------------------------------------------------- main window

var MAIN_CSS = [
  ".window{position:relative;width:900px;height:600px;display:flex;flex-direction:column}",
  ".menubar{height:28px;display:flex;align-items:center;gap:2px;padding:0 6px;background:#FFFFFF;border-bottom:1px solid #E7E6E0;font-size:13px;flex:none}",
  ".menubar span{padding:3px 9px;border-radius:5px}",
  ".menubar span.open{background:#EFEEE8}",
  ".shell{flex:1;min-height:0;display:flex}",
  "nav{width:200px;flex:none;background:#F7F6F1;border-right:1px solid #E7E6E0;display:flex;flex-direction:column;gap:2px;padding:14px 10px;box-sizing:border-box}",
  ".brand{display:flex;align-items:center;gap:10px;padding:0 6px 14px;font:600 18px 'Noto Sans',sans-serif}",
  ".nav{display:flex;align-items:center;gap:10px;height:32px;padding:0 10px;border-radius:7px;color:#4E4E4A;font-weight:500}",
  ".nav.on{background:#E8EEFB;color:#1E3A7B}",
  ".nav .n{margin-left:auto;font-size:11px;color:#6B6B66}",
  ".agent{margin-top:auto;padding:10px;border-radius:8px;background:#FFFFFF;border:1px solid #E7E6E0;font-size:12px;display:flex;flex-direction:column;gap:4px}",
  "main{flex:1;min-width:0;min-height:0;display:flex;flex-direction:column}",
  ".status{height:28px;flex:none;display:flex;align-items:center;gap:8px;padding:0 12px;background:#FFFFFF;border-top:1px solid #E7E6E0;font-size:12px;color:#2B2B28}",
  ".toolbar{display:flex;align-items:center;gap:6px;padding:10px 12px;flex:none;background:#FFFFFF;border-bottom:1px solid #E7E6E0}",
  ".content{flex:1;min-height:0;padding:12px;display:flex;flex-direction:column;gap:12px}",
  ".card{background:#FFFFFF;border:1px solid #E7E6E0;border-radius:10px;overflow:hidden;display:flex;flex-direction:column}",
  ".card-head{display:flex;align-items:center;gap:8px;height:34px;padding:0 12px;background:#F5F4EF;font-size:12px;font-weight:600;color:#4E4E4A}",
  ".card-head .muted{font-weight:400}",
  ".hrow{display:grid;grid-template-columns:136px minmax(0,1fr) 124px 204px;gap:10px;align-items:center;height:36px;padding:0 12px;border-top:1px solid #EFEEE8}",
  ".hrow .chip{max-width:124px;overflow:hidden;text-overflow:ellipsis;box-sizing:border-box}",
  ".hcols{display:grid;grid-template-columns:136px minmax(0,1fr) 124px 204px;gap:10px;align-items:center;height:26px;padding:0 12px;font-size:11px;color:#6B6B66;font-weight:500;border-top:1px solid #EFEEE8}",
  ".hrow.sel{background:#E8EEFB}",
  ".hname{display:flex;align-items:center;gap:8px;min-width:0;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
  ".hname .ic{display:flex;color:#6B6B66}",
  ".addr{font:12px 'Noto Sans Mono',monospace;color:#4E4E4A;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
  ".acts{display:flex;gap:6px;justify-content:flex-end}",
  "mark{background:#FBF1D9;color:inherit;border-radius:3px;padding:0}",
  ".banner{display:flex;align-items:center;gap:10px;padding:6px 6px 6px 12px;border-radius:8px;font-size:13px}",
  ".input.err{border:1.5px solid #C2372B}",
  ".hint.err{color:#A3301F}",
  ".krow{display:grid;grid-template-columns:minmax(0,1fr) 150px 140px;gap:10px;align-items:center;min-height:52px;padding:6px 12px;border-top:1px solid #EFEEE8;box-sizing:border-box}"
].join('\n');

var PROFILES = [
  ['web-01', 'deploy@web-01.example.com', '22', ['chip-p', icon('key', 12) + 'servers_ed25519'], 'Windows Terminal'],
  ['shop-staging', 'deploy@staging.shop.example.com', '2222', ['chip-p', icon('key', 12) + 'servers_ed25519'], 'Windows Terminal'],
  ['db-backup', 'backup@10.0.4.17', '22', ['', icon('lock', 12) + 'Password'], 'PowerShell 7'],
  ['storage', 'files@storage.example.net', '22', ['chip-p', icon('key', 12) + 'storage.ppk'], 'Windows Terminal'],
  // Milestone 10: a profile without a key file (an old Agent profile that could not be matched).
  ['web-02', 'deploy@web-02.example.com', '22', ['chip-warn', icon('warn', 12, '#E3AE34') + 'No key'], 'Windows Terminal']
];

var CONFIG_HOSTS = [
  ['bastion', 'ops@bastion.example.com', '22', ['', icon('key', 12) + 'ops_rsa'], ''],
  ['build-runner', 'ci@build.example.com', '22', ['', 'via bastion'], ''],
  ['pi-home', 'pi@192.168.1.40', '22', ['', 'Default'], '']
];

// The hosts that make the list longer than the window (screen 1.1p).
var MORE_CONFIG_HOSTS = ['nas', 'git-mirror', 'lab-vm', 'printer', 'camera', 'router'].map(function (name) {
  return [name, 'admin@' + name + '.example.com', '22', ['', 'Default'], ''];
});

/**
 * Builds one host row.
 * @param {Array} h - [name, user@host, port, [chip class, chip html], terminal].
 * @param {boolean} fromConfig - true for a host read from ~/.ssh/config.
 * @param {string} cls - extra row class.
 * @param {string} highlight - text to mark in the name, or ''.
 * @param {string} gridStyle - inline style that changes the column widths, or ''.
 * @returns {string} HTML of the row.
 */
function hostRow(h, fromConfig, cls, highlight, gridStyle) {
  var name = h[0];
  var address = h[1] + (h[2] !== '22' ? ':' + h[2] : '');
  if (highlight) {
    name = name.replace(highlight, '<mark>' + highlight + '</mark>');
    address = address.replace(highlight, '<mark>' + highlight + '</mark>');
  }
  var extra = fromConfig
    ? '<span class="btn btn-t">' + icon('import', 12) + 'Import</span>'
    : '<span class="btn btn-t btn-i" style="width:24px" aria-label="Edit profile">' + icon('gear', 14) + '</span>';
  return '<div class="hrow' + (cls ? ' ' + cls : '') + '"' + gridStyle + '><span class="hname"><span class="ic">' + icon('server') + '</span>' + name + '</span>' +
    '<span class="addr">' + address + '</span><span><span class="chip ' + h[3][0] + '">' + h[3][1] + '</span></span>' +
    '<span class="acts"><span class="btn btn-t">' + icon('terminal', 12) + 'Terminal</span><span class="btn btn-t">SFTP</span>' + extra + '</span></div>';
}

/**
 * Builds the main window.
 * @param {object} o - search (text or ''), banner (HTML or ''), overlay, menuOpen, fileMenu,
 *   keys ('unlocked' (default), 'none' (no status bar) or 'down' when the agent pipe could not be
 *   created), columns (the options of hostsPage for the column widths).
 * @returns {string} HTML of the window.
 */
function mainWindow(o) {
  var menubar = '<div class="menubar"><span' + (o.fileMenu ? ' class="open"' : '') + '>File</span><span' + (o.menuOpen ? ' class="open"' : '') + '>Help</span></div>';
  // Milestone 10: no sidebar and no Keys page. The status bar shows the unlocked keys and is
  // hidden while none are unlocked and the agent runs.
  var status = '';
  if (o.keys === 'down') {
    status = '<div class="status"><span class="dot" style="background:#C2372B"></span><b style="font-weight:600;color:#A3301F">Agent not running.</b>' +
      '<span class="muted">Another PenSSH already uses the agent pipe; terminals ask for passphrases.</span></div>';
  } else if (o.keys === 'single') {
    // Milestone 11: one key unlocked, no program allowed. While an access dialog is up the bar stays as it
    // is; only after Escape hid the dialog does it name the waiting requests and offer Open.
    status = '<div class="status"><span class="dot" style="background:#267A4A"></span>1 key unlocked<span class="muted">· locks in 47 min</span>' +
      '<span class="btn btn-t" style="height:20px">' + icon('lock', 12) + 'Lock all</span></div>';
  } else if (o.keys === 'allowed') {
    // Milestone 11: a program was allowed to use a key; Activity opens the Program access log.
    status = '<div class="status"><span class="dot" style="background:#267A4A"></span>1 key unlocked<span class="muted">· locks in 47 min · 1 program allowed</span>' +
      '<span class="btn btn-t" style="height:20px">' + icon('shield', 12) + 'Activity</span>' +
      '<span class="btn btn-t" style="height:20px">' + icon('lock', 12) + 'Lock all</span></div>';
  } else if (o.keys !== 'none') {
    status ='<div class="status"><span class="dot" style="background:#267A4A"></span>2 keys unlocked<span class="muted">· the first locks in 12 min</span>' +
      '<span class="btn btn-t" style="height:20px">' + icon('lock', 12) + 'Lock all</span></div>';
  }
  return '<div class="window">' + menubar + '<main>' + hostsPage(o.search, o.banner || '', o.columns) + '</main>' + status + (o.overlay || '') + '</div>';
}

/**
 * Builds the Hosts page.
 * @param {string} search - search text, or '' for no search.
 * @param {string} banner - HTML of an error banner above the cards, or ''.
 * @param {object} columns - optional (host list column widths, screen 1.1i): nameWidth (default
 *   136), line (true draws the hover line of the Name handle in both head rows), tip (text of the
 *   tooltip of the cut address in the second profile row), selected (index of the selected profile
 *   row, default 0; screen 1.1j), long (true lists MORE_CONFIG_HOSTS too; screen 1.1p).
 * @returns {string} HTML of the page.
 */
function hostsPage(search, banner, columns) {
  columns = columns || {};
  var searchBox = search
    ? '<span class="input focus" style="width:240px;height:32px">' + icon('search', 14, '#6B6B66') + '<span>' + search + '</span><span style="width:1px;height:16px;background:#2B2B28;margin-left:-5px"></span><span style="flex:1"></span>' + icon('x', 14, '#6B6B66') + '</span>'
    : '<span class="input" style="width:240px;height:32px">' + icon('search', 14, '#6B6B66') + '<span class="ph">Search hosts</span><span style="flex:1"></span><span class="small ph">Ctrl+F</span></span>';
  var toolbar = '<div class="toolbar"><span class="btn btn-p">' + icon('plus') + 'New profile</span>' +
    '<span style="flex:1"></span>' + searchBox + '<span class="btn">' + icon('gear', 16) + 'Settings</span></div>';

  var profiles = PROFILES;
  var hosts = columns.long ? CONFIG_HOSTS.concat(MORE_CONFIG_HOSTS) : CONFIG_HOSTS;
  if (search) {
    profiles = PROFILES.filter(function (h) { return (h[0] + h[1]).indexOf(search) >= 0; });
    hosts = CONFIG_HOSTS.filter(function (h) { return (h[0] + h[1]).indexOf(search) >= 0; });
  }
  var nameWidth = columns.nameWidth || 136;
  var gridStyle = nameWidth === 136 ? '' : ' style="grid-template-columns:' + nameWidth + 'px minmax(0,1fr) 124px 204px"';
  // The hover line of a handle: 2 points wide, centred on the border (12 padding + the column + 5).
  var handleLine = columns.line ? '<i class="hline" style="left:' + (12 + nameWidth + 5 - 1) + 'px"></i>' : '';
  var cols = '<div class="hcols"' + gridStyle + '><span>Name</span><span>User and host</span><span>Login</span><span></span>' + handleLine + '</div>';
  var profileRows = profiles.map(function (h, i) { return hostRow(h, false, (!search && i === (columns.selected || 0)) ? 'sel' : '', search, gridStyle); }).join('');
  var hostRows = hosts.map(function (h) { return hostRow(h, true, '', search, gridStyle); }).join('');
  var profileCard = '<div class="card"><div class="card-head">Profiles <span class="muted">· ' + profiles.length + (search ? ' of ' + PROFILES.length : '') + '</span></div>' + cols + profileRows + '</div>';
  var configCard = '<div class="card"><div class="card-head">From ~/.ssh/config <span class="muted">· ' + hosts.length + (search ? ' of ' + CONFIG_HOSTS.length : '') + ' · read only, Import makes a profile</span>' +
    // Milestone 10: opens the file in the user's editor; PenSSH reads it again when it changes.
    '<span style="flex:1"></span><span class="btn btn-t" style="font-weight:400">' + icon('file', 12) + 'Open ~/.ssh/config</span></div>' +
    (hosts.length ? cols + hostRows : '<div class="empty hatch" style="height:64px;margin:8px"><span>No host in ~/.ssh/config matches "' + search + '".</span></div>') + '</div>';
  // The tooltip of a cut address: below the address cell of the second profile row.
  var tip = columns.tip ? '<div class="tip" style="left:' + (nameWidth + 34) + 'px;top:232px">' + columns.tip + '</div>' : '';
  var scroll = columns.long ? '<i class="fade"></i><i class="bar"></i>' : '';
  return toolbar + '<div class="content">' + banner + profileCard + configCard + scroll + '</div>' + tip;
}

/**
 * Builds the body of the Settings dialog (milestone 10): the lock time of unlocked keys and the
 * default terminal.
 * @param {boolean} open - true while the lock time list is open (focus frame).
 * @returns {string} HTML of the body.
 */
function settingsBody(open, setUp, noCli, pathNote) {
  return settingsKeysAndTerminal(open) + otherPrograms(setUp, noCli, pathNote) +
    '<div class="note note-info" style="font-size:12px">' + icon('info', 16, '#6B6B66') + '<div>Unlocked keys stay in PenSSH\'s memory only. Terminals PenSSH opens use a pipe of their own; other programs use <span class="mono">\\\\.\\pipe\\penssh-agent-dev</span>, open to your Windows account only, and ask first.</div></div>';
}

/**
 * Builds the "Other programs" section of the Settings dialog (milestone 11).
 * @param {boolean} setUp - true when ~/.ssh/config includes PenSSH's hosts and the penssh
 *   command is on PATH.
 * @param {boolean} noCli - true for a debug build: the PATH row is not available.
 * @param {string} pathNote - optional warning text under the PATH row (milestone 17: the copy
 *   on PATH could not be updated).
 * @returns {string} HTML of the section.
 */
function otherPrograms(setUp, noCli, pathNote) {
  function row(iconName, title, state, ok, button) {
    return '<div style="display:flex;align-items:center;gap:10px;padding:6px 10px;border:1px solid #E7E6E0;border-radius:8px">' +
      icon(iconName, 16, '#6B6B66') + '<div style="flex:1;min-width:0"><div style="font-weight:600">' + title + '</div>' +
      '<div class="small" style="color:' + (ok ? '#267A4A' : '#6B6B66') + '">' + state + '</div></div>' + button + '</div>';
  }
  var ssh = setUp
    ? row('terminal', 'ssh &lt;host&gt; with the ssh of Windows', '~/.ssh/config includes PenSSH\'s hosts', true, '')
    : row('terminal', 'ssh &lt;host&gt; with the ssh of Windows', 'Not set up', false, '<span class="btn btn-s">Add to ~/.ssh/config…</span>');
  var path = setUp
    ? row('file', 'The penssh command on PATH', 'On PATH', true, '<span class="btn btn-s">Remove from PATH</span>')
    : row('file', 'The penssh command on PATH', 'Not on PATH', false, '<span class="btn btn-s">Add to PATH…</span>');
  if (noCli) {
    // A debug build never copies the penssh command (milestone 17).
    path = row('file', 'The penssh command on PATH', 'Not available in this build', false, '');
  }
  if (pathNote) {
    // Milestone 17: the copy of the command on PATH could not be updated.
    path += '<div class="small" style="color:#7A5200;display:flex;align-items:center;gap:6px;margin-top:-2px">' +
      icon('warn', 12, '#E3AE34') + '<span>' + pathNote + '</span></div>';
  }
  return '<div class="field"><label>Other programs</label>' + ssh + path +
    '<div class="hint">Programs ask before they use a profile\'s key or password. Run <span class="mono">penssh --help</span> in a terminal to see the commands.</div></div>';
}

/**
 * Builds the lock time and default terminal fields of the Settings dialog (milestone 10).
 * @param {boolean} open - true while the lock time list is open (focus frame).
 * @returns {string} HTML of the two fields.
 */
function settingsKeysAndTerminal(open) {
  return field('Lock unlocked keys after',
      '<span class="input' + (open ? ' focus' : '') + '" style="justify-content:space-between">1 hour' + icon('chevron', 14, '#6B6B66') + '</span>',
      'PenSSH asks for a key\'s passphrase the first time a terminal, SFTP window or other program uses it, then keeps the key in memory for this long. Closing PenSSH always locks every key.') +
    field('Default terminal',
      '<span class="input" style="justify-content:space-between">Windows Terminal' + icon('chevron', 14, '#6B6B66') + '</span>',
      'Every terminal PenSSH opens uses it.');
}

// ---------------------------------------------------------------- screens

var screens = [];

screens.push({
  number: '1.1', file: '1.1-main.html', title: 'Main window · Hosts', size: [900, 600],
  description: 'Main window, Hosts page: app profiles and the hosts of ~/.ssh/config, first profile selected.',
  css: MAIN_CSS, body: mainWindow({ search: '' })
});

screens.push({
  number: '1.1b', file: '1.1b-main-search.html', title: 'Main window · Hosts, searching', size: [900, 600],
  description: 'Main window, Hosts page while searching "st": matches are marked, both lists are filtered.',
  css: MAIN_CSS, body: mainWindow({ search: 'st' })
});

var COLUMNS_CSS = [
  ".hcols{position:relative}",
  ".hline{position:absolute;top:0;bottom:0;width:2px;background:#2E54B8}",
  ".tip{position:absolute;background:#FFFFFF;border-radius:10px;padding:6px;box-shadow:0 10px 28px rgba(43,43,40,.16);font-size:13px;color:#2B2B28;white-space:nowrap;z-index:4}"
].join('\n');

screens.push({
  number: '1.1i', file: '1.1i-main-columns.html', title: 'Main window · Hosts, column widths', size: [900, 600],
  description: 'Hosts page with the Name column dragged wider (240 points) in both lists. The pointer is on the Name handle: the 2-point line shows in the head row of both cards. The address of shop-staging is cut, so hovering it shows the whole address in a tooltip.',
  css: MAIN_CSS + '\n' + COLUMNS_CSS,
  body: mainWindow({
    search: '',
    columns: { nameWidth: 240, line: true, tip: 'deploy@staging.shop.example.com:2222' }
  })
});

// Owner decision 2026-12-17: right-click menu of a profile row. The config card's
// rows have no menu. The pointer is on the second row, which the right-click selected.
var profileRowMenu = menu([
  ['Open terminal', '', '', 'terminal'],
  ['Open SFTP', '', '', 'folder'],
  'sep',
  ['Edit…', '', '', ''],
  ['Duplicate', '', '', 'copy'],
  'sep',
  ['Move up', '', '', ''],
  ['Move down', '', '', ''],
  'sep',
  ['Copy ssh command', '', '', ''],
  ['Copy address', '', '', ''],
  'sep',
  ['Delete…', '', 'danger', 'trash']
], 100, 218, 220);

screens.push({
  number: '1.1j', file: '1.1j-main-row-menu.html', title: 'Main window · Hosts, right-click on a profile', size: [900, 600],
  description: 'Right-click on the profile row shop-staging, which the click selected. Open terminal and Open SFTP do what the row buttons do; Edit… opens Edit profile; Duplicate opens New profile filled with a copy (name "shop-staging copy"), nothing is saved until Save; Move up and Move down move the profile one place in the saved order and save at once (Move up is off on the first profile, Move down on the last, both while the search has text, with the tooltip "Clear the search to move profiles: it shows only some of them."; the row stays selected); Copy ssh command puts "ssh shop-staging" on the clipboard (the profile\'s Host name in PenSSH\'s generated ssh config; the line is off, with a tooltip, for a profile the config leaves out); Copy address puts the row\'s user@host[:port] text on the clipboard; Delete… asks first (screen 1.2c) and Cancel closes it. The hosts of ~/.ssh/config have no menu.',
  css: MAIN_CSS + '\n' + COLUMNS_CSS,
  body: mainWindow({ search: '', columns: { selected: 1 }, overlay: profileRowMenu })
});

var terminalErrorBanner = '<div class="banner note-err">' + icon('warn', 16, '#C2372B') +
  '<span><b style="font-weight:600">Could not open a terminal for web-01.</b> Windows Terminal (wt.exe) was not found. Pick another terminal in Settings.</span>' +
  '<span style="flex:1"></span><span class="btn btn-t btn-i" style="width:24px;background:transparent;border-color:transparent" aria-label="Dismiss">' + icon('x', 14, '#A3301F') + '</span></div>';

screens.push({
  number: '1.1c', file: '1.1c-main-error.html', title: 'Main window · Hosts, error', size: [900, 600],
  description: 'Hosts page with an error banner: a terminal that could not start. Errors reading or saving profiles.toml and reading ~/.ssh/config use the same banner. The x dismisses it.',
  css: MAIN_CSS, body: mainWindow({ search: '', banner: terminalErrorBanner })
});

var sshSteps = 'Terminals need the OpenSSH Client of Windows. Install it in Settings &gt; System &gt; Optional features &gt; Add a feature &gt; OpenSSH Client, or run in an admin PowerShell: Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0. SFTP windows work without it.';

/**
 * Builds the error banner of a missing ssh.exe, with its install button.
 * @param {string} title - bold first sentence.
 * @param {string} detail - the rest.
 * @param {string} state - 'install' (button "Install OpenSSH Client"), 'installing' (spinner and
 *   an off "Installing…" button) or 'again' (button "Try again").
 * @returns {string} HTML of the banner.
 */
function sshBanner(title, detail, state) {
  var lead = state === 'installing'
    ? '<div class="spin" style="flex:none;border-color:#E9C4BE;border-top-color:#C2372B"></div>'
    : icon('warn', 16, '#C2372B');
  var button = state === 'installing'
    ? '<span class="btn btn-s btn-off">Installing…</span>'
    : '<span class="btn btn-s btn-p">' + icon(state === 'again' ? 'refresh' : 'download', 14) + (state === 'again' ? 'Try again' : 'Install OpenSSH Client') + '</span>';
  return '<div class="banner note-err">' + lead +
    '<span><b style="font-weight:600">' + title + '</b> ' + detail + '</span>' +
    '<span style="flex:1"></span>' + button +
    '<span class="btn btn-t btn-i" style="width:24px;background:transparent;border-color:transparent" aria-label="Dismiss">' + icon('x', 14, '#A3301F') + '</span></div>';
}

screens.push({
  number: '1.1d', file: '1.1d-main-ssh-missing.html', title: 'Main window · Hosts, ssh missing', size: [900, 600],
  description: 'Hosts page with the error banner for a missing ssh.exe (OpenSSH Client not installed), shown at start and when a terminal is opened. The button installs the feature through the Windows UAC prompt. SFTP windows still work.',
  css: MAIN_CSS, body: mainWindow({ search: '', banner: sshBanner('ssh.exe was not found.', sshSteps, 'install') })
});

screens.push({
  number: '1.1e', file: '1.1e-main-ssh-installing.html', title: 'Main window · Hosts, installing OpenSSH', size: [900, 600],
  description: 'The ssh-missing banner while the install runs: a spinner and the button "Installing…" switched off. The install can take a minute or more; PenSSH stays usable.',
  css: MAIN_CSS, body: mainWindow({ search: '', banner: sshBanner('ssh.exe was not found.', sshSteps, 'installing') })
});

screens.push({
  number: '1.1f', file: '1.1f-main-ssh-failed.html', title: 'Main window · Hosts, OpenSSH install failed', size: [900, 600],
  description: 'The banner after the install failed: the reason (UAC declined: "Windows did not give permission."; exit code not 0: "Windows could not add the feature ..."), the manual steps and the button "Try again".',
  css: MAIN_CSS, body: mainWindow({ search: '', banner: sshBanner('OpenSSH Client could not be installed.', 'Windows did not give permission. ' + sshSteps, 'again') })
});

screens.push({
  number: '1.1g', file: '1.1g-main-ssh-installed.html', title: 'Main window · Hosts, OpenSSH installed', size: [900, 600],
  description: 'After a successful install the banner closes and this green note shows in its place for 5 seconds.',
  css: MAIN_CSS, body: mainWindow({ search: '', banner: '<div class="banner note-ok">' + icon('check', 16, '#267A4A') + '<span>OpenSSH Client is installed.</span></div>' })
});

/**
 * Builds a labelled form field.
 * @param {string} label - field label.
 * @param {string} control - control HTML.
 * @param {string} hint - hint under the control, or ''.
 * @returns {string} HTML of the field.
 */
function field(label, control, hint) {
  return '<div class="field"><label>' + label + '</label>' + control + (hint ? '<div class="hint">' + hint + '</div>' : '') + '</div>';
}

/**
 * Builds the Key field of the profile dialog (milestone 10): the profile's own key file, or an
 * empty box with Import key….
 * @param {object} k - name ('' for no key yet), type, path, state ('unlocked' or 'locked'),
 *   warnings (texts), saved (true when its passphrase is in Credential Manager), error (text or '').
 * @returns {string} HTML of the control, its warnings and its hint.
 */
function keyField(k) {
  var box;
  if (!k.name) {
    box = '<div style="display:flex;align-items:center;gap:10px;padding:3px 4px 3px 12px;border-radius:7px;background:#FFFFFF;border:' + (k.error ? '1.5px solid #C2372B' : '1px dashed #B5B5AF') + '">' +
      icon('key', 16, '#6B6B66') + '<span class="muted">No key yet</span><span style="flex:1"></span>' +
      '<span class="btn btn-p btn-s">' + icon('import', 14) + 'Import key…</span></div>';
  } else {
    var state = k.state === 'unlocked'
      ? '<span class="chip chip-ok" style="height:20px">' + icon('unlock', 12) + 'Unlocked</span>'
      : '<span class="chip" style="height:20px">' + icon('lock', 12) + 'Locked</span>';
    box = '<div style="display:flex;align-items:center;gap:10px;padding:7px 8px 7px 12px;border-radius:7px;border:1px solid #B5B5AF;background:#FFFFFF">' +
      icon('key', 16, '#6B6B66') + '<div style="flex:1;min-width:0"><div style="display:flex;align-items:center;gap:8px;font-weight:600">' + k.name +
      ' <span class="chip" style="height:20px">' + k.type + '</span>' + state + '</div>' +
      '<div class="small muted mono" style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis">' + k.path + '</div></div>' +
      '<span class="btn btn-s">Change…</span></div>';
  }
  var extra = '';
  (k.warnings || []).forEach(function (text) {
    extra += '<div class="small" style="color:#7A5200;display:flex;align-items:center;gap:5px">' + icon('warn', 12, '#E3AE34') + text + '</div>';
  });
  if (k.saved) {
    extra += '<div class="small" style="display:flex;align-items:center;gap:6px">' + icon('lock', 12, '#267A4A') +
      'Passphrase saved in Windows Credential Manager<span class="btn btn-t" style="margin-left:4px">Forget</span></div>';
  }
  if (k.error) {
    extra += '<div class="hint err">' + k.error + '</div>';
  } else if (!k.name) {
    extra += '<div class="hint">The private key file this server accepts. PenSSH keeps only its path.</div>';
  }
  return box + (extra ? '<div style="display:flex;flex-direction:column;gap:4px;margin-top:2px">' + extra + '</div>' : '');
}

/**
 * Builds the fields of the profile dialog.
 * @param {object} f - name, host, port, user, hostError, portError (error texts or ''),
 *   login: 'password' to show the saved password row instead of the key, and key: the Key field
 *   (see keyField).
 * @returns {string} HTML of the form.
 */
function profileForm(f) {
  var loginSeg = f.login === 'password'
    ? '<div class="seg" style="height:32px"><span>Key</span><span class="on">Password</span></div>'
    : '<div class="seg" style="height:32px"><span class="on">Key</span><span>Password</span></div>';
  var keyOrPassword = f.login === 'password'
    ? field('Password', '<div style="display:flex;gap:6px;align-items:center"><span class="input" style="flex:1;gap:6px">' + icon('lock', 14, '#267A4A') + 'Saved in Windows Credential Manager</span><span class="btn">Forget</span></div>', 'Forget deletes it there; the next connection asks for it.')
    : field('Key', keyField(f.key || {}), '');
  var hostInput = f.host ? '<span class="input mono small' + (f.hostError ? ' err' : '') + '">' + f.host + '</span>'
    : '<span class="input' + (f.hostError ? ' err' : '') + '"></span>';
  var portInput = '<span class="input mono small' + (f.portError ? ' err' : '') + '">' + f.port + '</span>';
  var errors = [f.hostError, f.portError].filter(function (error) { return error; });
  var hostErrors = errors.length ? '<div class="hint err" style="margin-top:-7px">' + errors.join(' ') + '</div>' : '';
  // Milestone 11: the name the profile has for ssh in other programs.
  // It sits at the right of the Name label, so the dialog keeps its height.
  var nameLabel = f.alias
    ? '<span style="display:flex;align-items:baseline"><span>Name</span><span style="flex:1"></span><span class="small muted" style="font-weight:400">Other programs: ssh <span class="mono">' + f.alias + '</span></span></span>'
    : 'Name';
  return '<div style="display:grid;grid-template-columns:minmax(0,1fr);gap:10px">' +
    field(nameLabel, '<span class="input' + (errors.length ? '' : ' focus') + '">' + f.name + '</span>', '') +
    '<div style="display:grid;grid-template-columns:1fr 80px;gap:10px">' + field('Host', hostInput, '') + field('Port', portInput, '') + '</div>' + hostErrors +
    '<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">' + field('User', '<span class="input">' + f.user + '</span>', '') +
    field('Login with', loginSeg, '') + '</div>' +
    keyOrPassword +
    field('ProxyJump', '<span class="input"><span class="ph">none</span></span>', '') +
    field('Remote folder', '<span class="input mono small">/var/www/shop</span>', '') + '</div>';
}

/** The key of the fixture profiles web-01 and shop-staging, with the loose-ACL warning. */
var SERVERS_KEY_LOOSE = {
  name: 'servers_ed25519', type: 'ED25519', path: '~/.ssh/servers_ed25519', state: 'unlocked',
  warnings: ['Other Windows accounts can read this file']
};

screens.push({
  number: '1.2', file: '1.2-profile-edit.html', title: 'Edit profile', size: [900, 600],
  description: 'Edit profile dialog over the main window. Login with Key: the profile\'s own key file with Change…, its state and a warning under it (milestone 10); the hint at the right of Name gives the host name for other programs (milestone 11).',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Edit profile', subtitle: 'Saved in %APPDATA%\\penssh\\profiles.toml, with no passwords.',
      body: profileForm({ name: 'shop-staging', alias: 'shop-staging', host: 'staging.shop.example.com', port: '2222', user: 'deploy', hostError: '', portError: '', key: SERVERS_KEY_LOOSE }), width: 500,
      foot: '<span class="btn btn-d">' + icon('trash', 14) + 'Delete profile</span><span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.2b', file: '1.2b-profile-new-error.html', title: 'New profile with errors', size: [900, 600],
  description: 'New profile dialog after Save with a missing host, a wrong port and no key: the fields are marked and nothing is saved. A new profile has no Delete button.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'New profile', subtitle: 'Saved in %APPDATA%\\penssh\\profiles.toml, with no passwords.',
      body: profileForm({ name: 'web-03', alias: 'web-03', host: '', port: '22x', user: 'deploy', hostError: 'Enter a host name or address.', portError: 'The port is a number from 1 to 65535.', key: { error: 'Import the key file this server accepts.' } }), width: 500,
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.2d', file: '1.2d-profile-password.html', title: 'Edit profile with a saved password', size: [900, 600],
  description: 'Edit profile with Login with Password and a password saved in Credential Manager: Forget deletes it. Without a saved one the row says "Asked when connecting" and has no Forget.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Edit profile', subtitle: 'Saved in %APPDATA%\\penssh\\profiles.toml, with no passwords.',
      body: profileForm({ name: 'db-backup', host: '10.0.4.17', port: '22', user: 'backup', hostError: '', portError: '', login: 'password' }), width: 500,
      foot: '<span class="btn btn-d">' + icon('trash', 14) + 'Delete profile</span><span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.2e', file: '1.2e-profile-no-key.html', title: 'New profile, no key yet', size: [900, 600],
  description: 'New profile with Login with Key and no key file yet (milestone 10): Import key… opens the Windows file picker in ~/.ssh. The same box shows for an old Agent profile that could not be matched to a key.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'none',
    overlay: dialog({
      title: 'New profile', subtitle: 'Saved in %APPDATA%\\penssh\\profiles.toml, with no passwords.',
      body: profileForm({ name: 'web-02', alias: 'web-02', host: 'web-02.example.com', port: '22', user: 'deploy', hostError: '', portError: '', key: {} }), width: 500,
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.2f', file: '1.2f-profile-key-saved.html', title: 'Edit profile, passphrase saved', size: [900, 600],
  description: 'Edit profile with a .ppk key that is locked and whose passphrase is saved in Credential Manager: Forget deletes the saved passphrase (milestone 10).',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Edit profile', subtitle: 'Saved in %APPDATA%\\penssh\\profiles.toml, with no passwords.',
      body: profileForm({ name: 'storage', alias: 'storage', host: 'storage.example.net', port: '22', user: 'files', hostError: '', portError: '',
        key: { name: 'storage.ppk', type: 'RSA 4096 · PPK v3', path: 'D:\\keys\\storage.ppk', state: 'locked', saved: true } }), width: 500,
      foot: '<span class="btn btn-d">' + icon('trash', 14) + 'Delete profile</span><span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

var deleteProfileBody =
  '<div>The profile is removed from profiles.toml.</div>' +
  '<div class="hint">Key files and ~/.ssh/config are not changed.</div>';

screens.push({
  number: '1.2c', file: '1.2c-profile-delete.html', title: 'Delete profile', size: [900, 600],
  description: 'Confirmation after Delete profile in Edit profile. Cancel is the default and goes back to Edit profile.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Delete profile web-01?', icon: icon('trash', 20, '#C2372B'), iconBg: '#FBEAE7', width: 420,
      body: deleteProfileBody,
      foot: '<span class="btn btn-dp">Delete</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

var aboutBody =
  '<div style="display:flex;flex-direction:column;gap:4px"><div>Version 0.1.0 · MIT License · © 2026 trananhmanh89</div>' +
  '<div class="muted small">An SSH profile manager and two-pane SFTP client for Windows.</div></div>' +
  '<div class="note note-info" style="font-size:12px;display:block">Contains code based on e-sh (github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License. Built with egui (MIT or Apache-2.0). Fonts: Noto Sans, SIL Open Font License 1.1.</div>' +
  '<div style="display:flex;gap:14px;font-size:12px"><a style="color:#2E54B8">Third-party licences</a><a style="color:#2E54B8">github.com/pencodio/penssh</a></div>';

/**
 * Builds the body of the Unlock key dialog.
 * @param {string} error - the message under the passphrase, or '' for none.
 * @returns {string} HTML of the body.
 */
function unlockBody(error) {
  var input = error
    ? '<span class="input err"></span>'
    : '<span class="input focus" style="letter-spacing:2px">••••••••••••<span style="width:1px;height:16px;background:#2B2B28;margin-left:1px"></span></span>';
  return field('Passphrase', input, '') +
    (error ? '<div class="hint err" style="margin-top:-7px">' + error + '</div>' : '') +
    '<div class="check"><span class="box">' + '</span>Remember in Windows Credential Manager</div>' +
    '<div class="hint" style="margin-top:-6px;padding-left:24px">Then PenSSH unlocks it without asking. Forget it in Edit profile.</div>';
}

/** The line of the passphrase prompt that says why it is asked (milestone 10). */
var UNLOCK_REASON = '<div>web-01 logs in with this key. PenSSH asks once; until the key locks, terminals, SFTP windows and allowed programs of every profile with this key log in without asking.</div>';

screens.push({
  number: '1.6', file: '1.6-unlock-for-terminal.html', title: 'Passphrase before a terminal', size: [900, 600],
  description: 'Terminal on a profile whose key is locked (milestone 10): PenSSH asks for the passphrase over the Hosts page, unlocks the key into its hidden agent and then opens the terminal, so ssh.exe never asks. Cancel opens no terminal.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'none',
    overlay: dialog({
      title: 'Unlock servers_ed25519', icon: icon('unlock', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 440,
      subtitle: '<span class="mono small">~/.ssh/servers_ed25519</span> · ED25519',
      body: UNLOCK_REASON + unlockBody(''),
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">' + icon('terminal', 14) + 'Unlock and open terminal</span>'
    })
  })
});

screens.push({
  number: '1.6b', file: '1.6b-unlock-wrong.html', title: 'Passphrase before a terminal, wrong', size: [900, 600],
  description: 'The passphrase prompt after a wrong passphrase: the field is marked and emptied, the dialog stays open.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'none',
    overlay: dialog({
      title: 'Unlock servers_ed25519', icon: icon('unlock', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 440,
      subtitle: '<span class="mono small">~/.ssh/servers_ed25519</span> · ED25519',
      body: UNLOCK_REASON + unlockBody('Wrong passphrase. Try again.'),
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">' + icon('terminal', 14) + 'Unlock and open terminal</span>'
    })
  })
});

screens.push({
  number: '1.7', file: '1.7-settings.html', title: 'Settings', size: [900, 600],
  description: 'Settings dialog, opened by the Settings button next to the search box or File > Settings…: the lock time of unlocked keys and the default terminal (milestone 10), and Other programs, not set up yet (milestone 11).',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Settings', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 560,
      body: settingsBody(false, false),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.7b', file: '1.7b-main-agent-down.html', title: 'Main window · Hosts, agent not running', size: [900, 600],
  description: 'Hosts when the agent pipe could not be created (another PenSSH runs, or an error): the status bar says so in red with the reason; terminals get no IdentityAgent option and ssh.exe asks for passphrases (milestone 10).',
  css: MAIN_CSS, body: mainWindow({ search: '', keys: 'down' })
});

screens.push({
  number: '1.4', file: '1.4-about.html', title: 'About PenSSH', size: [900, 600],
  description: 'About dialog, opened from Help in the menu bar, over the main window.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', menuOpen: false,
    overlay: dialog({
      title: 'PenSSH',
      icon: logo(44),
      iconBg: 'transparent', body: aboutBody,
      foot: '<span style="flex:1"></span><span class="btn btn-p">Close</span>'
    })
  })
});

screens.push({
  number: '1.4b', file: '1.4b-about-no-notices.html', title: 'About PenSSH, notices file missing', size: [900, 600],
  description: 'About dialog after Third-party licences was clicked and THIRD-PARTY-NOTICES.html is not next to penssh.exe (a build run from the source, or the exe copied alone).',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', menuOpen: false,
    overlay: dialog({
      title: 'PenSSH',
      icon: logo(44),
      iconBg: 'transparent',
      body: aboutBody +
        '<div class="note note-warn" style="font-size:12px">' + icon('warn', 16, '#7A5200') +
        '<div>THIRD-PARTY-NOTICES.html is not next to penssh.exe. It comes in the release zip.</div></div>',
      foot: '<span style="flex:1"></span><span class="btn btn-p">Close</span>'
    })
  })
});

var quitBody =
  '<div>Work in these SFTP windows has not finished:</div>' +
  '<div class="code" style="display:flex;flex-direction:column;gap:2px">web-01: 3 transfers, 2 archive jobs, 1 file open for editing<br>storage: 1 transfer</div>' +
  '<div class="hint">Quitting pauses transfers, which can be resumed the next time you open the host. Compress, extract, copy, move and delete jobs stop.</div>';

screens.push({
  number: '1.5', file: '1.5-quit-busy.html', title: 'Quit with transfers running', size: [900, 600],
  description: 'Asked when PenSSH quits (File > Quit or closing the main window) while SFTP windows have unfinished transfers, compress, extract, copy, move or delete jobs, or files open for editing. Cancel is the default.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Quit PenSSH?', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 440,
      body: quitBody,
      foot: '<span class="btn btn-dp">Quit</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

screens.push({
  number: '1.5b', file: '1.5b-quit-open.html', title: 'Quit with SFTP windows open', size: [900, 600],
  description: 'Asked when PenSSH quits (File > Quit or closing the main window) while SFTP windows are open but none has work left (with work left, 1.5 asks instead). Terminals are not counted: PenSSH does not track them, and they keep running after it quits. Cancel is the default.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Quit PenSSH?', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 440,
      body:
        '<div>These SFTP windows are open:</div>' +
        '<div class="code" style="display:flex;flex-direction:column;gap:2px">web-01<br>storage</div>' +
        '<div class="hint">Quitting closes them.</div>',
      foot: '<span class="btn btn-dp">Quit</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

screens.push({
  number: '2.1',file: '2.1-sftp.html', title: 'SFTP', size: [1100, 640],
  description: 'SFTP window, connected, three local files selected, empty queue. The connection status sits in the status bar at the bottom (no toolbar since 2026-12-14), and each pane has an Open terminal here button after Refresh.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'empty' })
});

screens.push({
  number: '2.1b', file: '2.1b-sftp-queue.html', title: 'SFTP · Queue', size: [1100, 640],
  description: 'SFTP window, Queue tab with transfers running, one done, one failed, one waiting. The list is scrolled by hand, so it does not follow the work and shows a Follow button at its bottom right corner. A grip in the gap above the bottom panel resizes the panel (drag; double-click resets it to 172 points).',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'queue', queue: { follow: true } })
});

screens.push({
  number: '2.1c', file: '2.1c-sftp-log.html', title: 'SFTP · Log', size: [1100, 640],
  description: 'SFTP window, Log tab.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'log' })
});

var connectFailedBanner = '<div class="banner note-err" style="border:1px solid #E9C4BE">' + icon('plug', 16, '#C2372B') +
  '<span><b style="font-weight:600">Could not connect.</b> Login failed: the server did not accept the key servers_ed25519 or the password.</span>' +
  '<span style="flex:1"></span><span class="btn btn-s btn-p">' + icon('refresh', 14) + 'Retry</span></div>';

screens.push({
  number: '2.1d', file: '2.1d-connect-failed.html', title: 'SFTP · Could not connect', size: [1100, 640],
  description: 'SFTP window after the first connection failed (network, timeout, login or host key not trusted): banner with the reason and Retry, remote pane empty, remote actions off. No automatic retries.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'failed', bottom: 'empty', banner: connectFailedBanner })
});

var operationErrorBanner = '<div class="banner note-err" style="border:1px solid #E9C4BE">' + icon('warn', 16, '#C2372B') +
  '<span><b style="font-weight:600">Could not delete logs.</b> Permission denied.</span>' +
  '<span style="flex:1"></span><span class="btn btn-t btn-i" style="width:24px;background:transparent;border-color:transparent" aria-label="Dismiss">' + icon('x', 14, '#A3301F') + '</span></div>';

screens.push({
  number: '2.1e', file: '2.1e-operation-error.html', title: 'SFTP · Operation failed', size: [1100, 640],
  description: 'SFTP window, connected, after a file operation failed: red banner with the reason and an x; the next error replaces it. The Log tab gets the same line.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'empty', banner: operationErrorBanner })
});

var editQueue = {
  follow: true,
  jobs: [
    ['edit', 'config.php', 1.0, '3.4 KB', '', 'Saved 12:47', 'Stop', 'open for editing, saves are uploaded', 'eye'],
    ['ok', 'invoice-2026-11.pdf', 1.0, '182 KB', '', 'Done', '', '', 'download'],
    ['run', '412 files (226 of 412, tar stream)', 0.55, '96.3 MB', '8.2 MB/s', '5 s', 'Cancel'],
    ['wait', 'Holiday/', 'busy', '', '', '64 found', 'Cancel'],
    ['run', 'backup-2026-12-08.sql.gz', 0.22, '1.2 GB', '6.1 MB/s', '2 min', 'Cancel', '', 'download']
  ],
  summary: 'Counting files… · 478 files found · 1 open for editing · <span style="display:inline-block;width:90px" class="bar busy"><i></i></span> 14.3 MB/s'
};

screens.push({
  number: '2.1f', file: '2.1f-sftp-queue-edit.html', title: 'SFTP · Queue with an edited file', size: [1100, 640],
  description: 'Queue tab with a remote file open for editing (its saves are uploaded; Stop ends the watch), a download, selected files sent as one tar stream, and a folder added while they run: it is counted before its files go, so the summary counts files again (no percent, a sliding bar) while the rows already running go on.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'queue', queue: editQueue })
});

var conflictBody =
  '<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">' +
  '<div style="border:1px solid #E7E6E0;border-radius:8px;padding:10px 12px"><div class="small muted">On the server</div><div style="font-weight:600;margin-top:2px">5.0 MB</div><div class="small muted">2026-11-20 09:02</div></div>' +
  '<div style="border:1.5px solid #2E54B8;border-radius:8px;padding:10px 12px;background:#F7F9FE"><div class="small muted">Uploading (newer)</div><div style="font-weight:600;margin-top:2px">5.3 MB</div><div class="small muted">2026-11-24 18:17</div></div></div>' +
  '<div style="display:flex;flex-direction:column;gap:8px">' +
  '<div class="check"><span class="radio"></span>Overwrite</div>' +
  '<div class="check"><span class="radio on"></span>Overwrite if newer</div>' +
  '<div class="check"><span class="radio"></span>Skip</div>' +
  '<div class="check"><span class="radio"></span>Keep both <span class="muted">(upload as IMG_20261124_181744 (1).jpg)</span></div></div>' +
  '<div class="check"><span class="box on">' + icon('check', 12) + '</span>Do the same for the other 6 files that already exist</div>';

screens.push({
  number: '2.2', file: '2.2-file-exists.html', title: 'File already exists', size: [1100, 640],
  description: 'File-exists dialog during an upload, over the SFTP window with the queue open.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'queue',
    overlay: dialog({
      title: 'IMG_20261124_181744.jpg already exists',
      subtitle: 'in <span class="mono small">/var/www/shop/uploads</span>',
      icon: icon('file', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: conflictBody,
      foot: '<span class="btn">Cancel upload</span><span style="flex:1"></span><span class="btn btn-p">Continue</span>'
    })
  })
});

var changedBody =
  '<div>Someone changed this file on the server after you opened it. Uploading your copy would replace their change.</div>' +
  '<div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">' +
  '<div style="border:1px solid #E7E6E0;border-radius:8px;padding:10px 12px"><div class="small muted">On the server now</div><div style="font-weight:600;margin-top:2px">3.6 KB</div><div class="small muted">2026-12-09 12:46</div></div>' +
  '<div style="border:1.5px solid #2E54B8;border-radius:8px;padding:10px 12px;background:#F7F9FE"><div class="small muted">Your edited copy</div><div style="font-weight:600;margin-top:2px">3.4 KB</div><div class="small muted">2026-12-09 12:47</div></div></div>' +
  '<div style="display:flex;flex-direction:column;gap:8px">' +
  '<div class="check"><span class="radio"></span>Overwrite the server\'s file</div>' +
  '<div class="check"><span class="radio on"></span>Keep both <span class="muted">(upload as config (1).php)</span></div>' +
  '<div class="check"><span class="radio"></span>Don\'t upload this save</div></div>';

screens.push({
  number: '2.2b', file: '2.2b-edit-changed.html', title: 'Edited file changed on the server', size: [1100, 640],
  description: 'A save of a file open for editing, when the file on the server changed since it was opened or last uploaded. Keep both is the default; Escape is Don\'t upload this save.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'queue', queue: editQueue,
    overlay: dialog({
      title: 'config.php changed on the server',
      subtitle: 'in <span class="mono small">/var/www/shop</span>',
      icon: icon('warn', 20, '#7A5200'), iconBg: '#FBF1D9',
      body: changedBody,
      foot: '<span style="flex:1"></span><span class="btn btn-p">Continue</span>'
    })
  })
});

var hostKeyBody =
  '<div>PenSSH has not connected to this server before. Check that the fingerprint matches the one your server admin gave you.</div>' +
  '<div style="display:grid;grid-template-columns:90px 1fr;gap:6px 10px;font-size:13px"><span class="muted">Host</span><span class="mono small">web-01.example.com:22</span>' +
  '<span class="muted">Key type</span><span>ED25519</span><span class="muted">Fingerprint</span><span class="mono small">SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w</span></div>' +
  '<div class="check"><span class="box on">' + icon('check', 12) + '</span>Save it in <span class="mono small">~/.ssh/known_hosts</span> (also used by ssh.exe)</div>';

screens.push({
  number: '2.3', file: '2.3-host-key-new.html', title: 'Unknown host key', size: [1100, 640],
  description: 'Host key prompt on the first connection, over the SFTP window while it connects.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connecting', bottom: 'empty',
    overlay: dialog({
      title: 'Trust this server?', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: hostKeyBody,
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">Trust and connect</span>'
    })
  })
});

var hostKeyChangedBody =
  '<div class="note note-err">' + icon('warn', 16, '#C2372B') + '<div>The server\'s key is not the one saved in <span class="mono small">~/.ssh/known_hosts</span>. Someone may be intercepting the connection, or the server was reinstalled.</div></div>' +
  '<div style="display:grid;grid-template-columns:90px 1fr;gap:6px 10px;font-size:13px"><span class="muted">Host</span><span class="mono small">web-01.example.com:22</span>' +
  '<span class="muted">Saved key</span><span class="mono small">ED25519 SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w</span>' +
  '<span class="muted">New key</span><span class="mono small" style="color:#A3301F">ED25519 SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq</span></div>' +
  '<div class="hint">Ask the server admin whether the key changed before you replace it.</div>';

screens.push({
  number: '2.3b', file: '2.3b-host-key-changed.html', title: 'Host key changed', size: [1100, 640],
  description: 'Host key changed warning, over the SFTP window while it connects. Cancel is the default.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connecting', bottom: 'empty',
    overlay: dialog({
      title: 'The server\'s key has changed', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 500,
      body: hostKeyChangedBody,
      foot: '<span class="btn btn-d">Replace the saved key</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

var passwordBody =
  field('Password', '<span class="input focus" style="letter-spacing:2px">••••••••••<span style="width:1px;height:16px;background:#2B2B28;margin-left:1px"></span></span>', '') +
  '<div class="check"><span class="box on">' + icon('check', 12) + '</span>Remember in Windows Credential Manager</div>' +
  '<div class="hint" style="margin-top:-6px;padding-left:24px">Saved only after the login works. Forget it later from the profile.</div>';

screens.push({
  number: '2.4', file: '2.4-password.html', title: 'Password', size: [1100, 640],
  description: 'Password prompt, over the SFTP window while it connects. The key passphrase prompt has the same shape.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connecting', bottom: 'empty',
    overlay: dialog({
      title: 'Password for backup@10.0.4.17', icon: icon('lock', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 420,
      body: passwordBody,
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">Connect</span>'
    })
  })
});

var disconnectedBanner = '<div class="banner note-err" style="border:1px solid #E9C4BE">' + icon('plug', 16, '#C2372B') +
  '<span><b style="font-weight:600">Disconnected since 12:41.</b> 5 attempts to reconnect failed. 2 transfers are paused and continue after reconnecting.</span>' +
  '<span style="flex:1"></span><span class="btn btn-s btn-p">' + icon('refresh', 14) + 'Reconnect</span></div>';

screens.push({
  number: '2.5', file: '2.5-disconnected.html', title: 'SFTP · Disconnected', size: [1100, 640],
  description: 'SFTP window after the connection dropped: banner with Reconnect, the remote pane dimmed, remote actions off.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'disconnected', bottom: 'queue', banner: disconnectedBanner })
});

var reconnectingBanner = '<div class="banner note-warn" style="border:1px solid #EBD49A">' +
  '<div class="spin" style="border-color:#F3E2B3;border-top-color:#E3AE34"></div>' +
  '<span><b style="font-weight:600">Connection lost at 12:41. Reconnecting, attempt 2 of 5 in 4 s…</b> Connection reset by peer. 2 transfers are paused.</span>' +
  '<span style="flex:1"></span><span class="btn btn-s">Stop</span><span class="btn btn-s btn-p">' + icon('refresh', 14) + 'Reconnect now</span></div>';

screens.push({
  number: '2.5b', file: '2.5b-reconnecting.html', title: 'SFTP · Reconnecting', size: [1100, 640],
  description: 'SFTP window while it reconnects by itself (up to 5 attempts, 2 to 30 s apart): countdown, Reconnect now and Stop. After the last attempt it becomes 2.5.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'reconnecting', bottom: 'queue', banner: reconnectingBanner })
});

/**
 * Builds an open menu (right-click menu or drop-down list) at a position in the window.
 * @param {Array} items - each [label, shortcut, extra class, icon name, checked] or 'sep'.
 * @param {number} left - x in the window.
 * @param {number} top - y in the window.
 * @param {number} width - menu width (default 220).
 * @returns {string} HTML of the menu.
 */
function menu(items, left, top, width) {
  var html = '<div class="menu" role="menu" style="left:' + left + 'px;top:' + top + 'px' + (width ? ';width:' + width + 'px' : '') + '">';
  for (var i = 0; i < items.length; i++) {
    var item = items[i];
    if (item === 'sep') {
      html += '<div class="msep"></div>';
      continue;
    }
    var mark = item[4] ? icon('check', 14, '#2E54B8') : (item[3] ? icon(item[3], 14, item[2] === 'danger' ? '#A3301F' : '#6B6B66') : '<span style="width:14px"></span>');
    html += '<div class="mi' + (item[2] ? ' ' + item[2] : '') + '" role="menuitem">' + mark + item[0] +
      (item[1] ? '<span class="k">' + item[1] + '</span>' : '') + '</div>';
  }
  return html + '</div>';
}

var rowMenu = menu([
  ['Open', 'Enter', '', 'file'],
  ['Open in terminal', '', '', 'terminal'],
  ['Upload to /var/www/shop', '', 'hov', 'upload'],
  'sep',
  ['Cut', 'Ctrl+X', '', 'cut'],
  ['Copy', 'Ctrl+C', '', 'copy'],
  ['Paste', 'Ctrl+V', '', 'paste'],
  'sep',
  ['Compress…', '', '', 'archive'],
  'sep',
  ['Rename', 'F2', '', ''],
  ['Copy path', '', '', ''],
  'sep',
  ['Delete', 'Del', 'danger', 'trash']
], 236, 143, 236);

screens.push({
  number: '2.6', file: '2.6-row-menu.html', title: 'SFTP · Right-click on files', size: [1100, 640],
  description: 'Right-click menu on the three selected local files (remote rows: screen 2.6d). Compress… since milestone 12; Extract here and Extract to… show only when every selected entry is an archive (screen 2.16). Cut, Copy and Paste since milestone 13; Copy path keeps no icon, since Copy has the copy icon. Open in terminal since milestone 14: on a folder row that folder, otherwise the folder the pane shows.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'empty', overlay: rowMenu })
});

var remoteRowMenu = menu([
  ['Open', 'Enter', '', 'file'],
  ['Open in terminal', '', '', 'terminal'],
  ['Download to D:\\Photos\\2026', '', 'hov', 'download'],
  ['Download to…', '', '', 'download'],
  'sep',
  ['Cut', 'Ctrl+X', '', 'cut'],
  ['Copy', 'Ctrl+C', '', 'copy'],
  ['Paste', 'Ctrl+V', '', 'paste'],
  'sep',
  ['Compress…', '', '', 'archive'],
  'sep',
  ['Rename', 'F2', '', ''],
  ['Permissions…', '', '', 'lock'],
  ['Copy path', '', '', ''],
  'sep',
  ['Delete', 'Del', 'danger', 'trash']
], 760, 99, 236);

var remoteSelectedRows = REMOTE_ROWS.map(function (row, index) {
  return index === 5 ? row.slice(0, 4).concat(['sel']) : row;
});

// The right-click gave the remote pane the keyboard: the local selection is grey (screen 2.15).
var greyLocalRows = LOCAL_ROWS.map(function (row) {
  return row[4] === 'sel' ? row.slice(0, 4).concat(['sel off']) : row;
});

screens.push({
  number: '2.6d', file: '2.6d-remote-row-menu.html', title: 'SFTP · Right-click on server files', size: [1100, 640],
  description: 'Right-click menu on a selected file of the remote pane: Download to the local folder, or Download to… with the Windows folder picker.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', overlay: remoteRowMenu, localRows: greyLocalRows,
    remoteRows: remoteSelectedRows, remoteFoot: '12 items · 1 selected (2.1 KB)'
  })
});

var emptyMenu = menu([
  ['New folder', '', 'hov', 'newfolder'],
  ['Paste', 'Ctrl+V', '', 'paste'],
  ['Open in terminal', '', '', 'terminal'],
  ['Refresh', 'F5', '', 'refresh'],
  ['Up', 'Backspace', '', 'up'],
  'sep',
  ['Show hidden files', '', '', '', true]
], 760, 281);

screens.push({
  number: '2.6b', file: '2.6b-empty-menu.html', title: 'SFTP · Right-click on empty space', size: [1100, 640],
  description: 'Right-click menu below the last row of the remote pane. Paste (milestone 13) pastes into the folder the pane shows.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'empty', overlay: emptyMenu })
});

var driveMenu = menu([
  ['C:  Windows', '', '', 'server'],
  ['D:  Data', '', 'hov', 'server', true],
  ['E:  USB drive', '', '', 'server']
], 122, 49, 180);

screens.push({
  number: '2.6c', file: '2.6c-drive-list.html', title: 'SFTP · Drive list', size: [1100, 640],
  description: 'The drive list of the local pane, open. The other drop-down lists (Terminal, Lock after) look the same.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'empty', overlay: driveMenu })
});

var deleteBody =
  '<div>These items go to the Recycle Bin:</div>' +
  '<div class="code" style="display:flex;flex-direction:column;gap:2px">IMG_20261124_181530.jpg<br>IMG_20261124_181611.jpg<br>IMG_20261124_181744.jpg</div>' +
  '<div class="hint">From D:\\Photos\\2026. You can get them back from the Recycle Bin. Remote files are deleted for good.</div>';

screens.push({
  number: '2.7', file: '2.7-delete.html', title: 'Delete files', size: [1100, 640],
  description: 'Confirmation before Delete (toolbar, Del key or right-click). Cancel is the default.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty',
    overlay: dialog({
      title: 'Delete 3 files?', icon: icon('trash', 20, '#C2372B'), iconBg: '#FBEAE7', width: 420,
      body: deleteBody,
      foot: '<span class="btn btn-dp">Delete</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

var renameBody = field('New name', '<span class="input focus"><span><span style="background:#C9D6F5">IMG_20261124_181530</span>.jpg</span></span>', '');

screens.push({
  number: '2.8', file: '2.8-rename.html', title: 'Rename', size: [1100, 640],
  description: 'Rename dialog (F2 or right-click). The name without its extension is selected. New folder uses the same dialog with an empty name.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty',
    overlay: dialog({
      title: 'Rename', subtitle: 'in D:\\Photos\\2026', width: 420,
      body: renameBody,
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Rename</span>'
    })
  })
});

var dragOverlay =
  '<div style="position:absolute;left:556px;top:12px;width:532px;height:404px;border:2px solid #2E54B8;border-radius:10px;background:rgba(232,238,251,.55);box-sizing:border-box;display:flex;align-items:center;justify-content:center;z-index:3">' +
  '<span style="background:#FFFFFF;border-radius:8px;padding:8px 14px;color:#1E3A7B;font-weight:600;box-shadow:0 6px 18px rgba(43,43,40,.12);display:flex;align-items:center;gap:8px">' + icon('upload', 16, '#2E54B8') + 'Drop to upload 3 files to /var/www/shop</span></div>' +
  '<div style="position:absolute;left:760px;top:259px;z-index:4;display:flex;align-items:center;gap:6px;background:#2E54B8;color:#FFFFFF;border-radius:6px;padding:4px 9px;font-size:12px;box-shadow:0 6px 16px rgba(43,43,40,.2)">' + icon('file', 14, '#FFFFFF') + '3 files</div>';

screens.push({
  number: '2.9', file: '2.9-drag.html', title: 'SFTP · Dragging files', size: [1100, 640],
  description: 'Dragging the three selected local files over the remote pane. Files dragged in from Explorer show the same drop target.',
  css: SFTP_CSS, body: sftpWindow({ status: 'connected', bottom: 'empty', overlay: dragOverlay })
});

var closeBody =
  '<div>2 transfers are running and 1 is waiting. Closing pauses them: the next time you open web-01 you can resume them where they stopped.</div>' +
  '<div>Closing stops 2 compress, extract, copy, move or delete jobs.</div>' +
  '<div class="note note-warn">' + icon('eye', 16, '#7A5200') + '<div>config.php is open for editing. Saves after the window closes are not uploaded.</div></div>';

screens.push({
  number: '2.10', file: '2.10-close-busy.html', title: 'Close with transfers running', size: [1100, 640],
  description: 'Asked when an SFTP window closes while transfers are waiting, running or paused, or files are open for editing. Cancel is the default.',
  css: SFTP_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'queue', queue: editQueue,
    overlay: dialog({
      title: 'Close web-01?', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 440,
      body: closeBody,
      foot: '<span class="btn btn-dp">Close window</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

// ---------------------------------------------------------------- milestone 9

var rightsMenu = menu([
  ['Open', 'Enter', '', 'file'],
  ['Download to D:\\Photos\\2026', '', '', 'download'],
  ['Download to…', '', '', 'download'],
  'sep',
  ['Rename', 'F2', '', ''],
  ['Permissions…', '', 'hov', 'lock'],
  ['Copy path', '', '', 'copy'],
  'sep',
  ['Delete', 'Del', 'danger', 'trash']
], 760, 291, 236);

var rightsSelectedRows = REMOTE_ROWS.map(function (row, index) {
  return index === 6 ? row.slice(0, 4).concat(['sel']) : row;
});

screens.push({
  number: '2.11', file: '2.11-remote-permissions.html', title: 'SFTP · Permissions and owner columns', size: [1100, 640],
  description: 'The remote pane with the Permissions and Owner columns, and the right-click menu on a server file with Permissions…',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', overlay: rightsMenu, rights: true, bookmarks: true,
    remoteRows: rightsSelectedRows, remoteFoot: '12 items · 1 selected (418 B)'
  })
});

/**
 * Builds one checkbox of the permissions grid.
 * @param {string} state - 'on', 'off' or 'mixed'.
 * @returns {string} HTML of the cell.
 */
function permBox(state) {
  var inner = '';
  var cls = 'box';
  if (state === 'on') {
    cls = 'box on';
    inner = icon('check', 12);
  } else if (state === 'mixed') {
    cls = 'box mixed';
    inner = '<i></i>';
  }
  return '<span class="c"><span class="' + cls + '">' + inner + '</span></span>';
}

/**
 * Builds the body of the Permissions dialog.
 * @param {object} p - rows (three arrays of 'on', 'off' or 'mixed' for owner, group and others),
 *   owner and group (names, or '' when the items differ), special (three states for set user ID,
 *   set group ID and sticky), octal (text, or '' for mixed), recursive (HTML after the grid, or '').
 * @returns {string} HTML of the body.
 */
function permissionsBody(p) {
  var labels = [
    'Owner' + (p.owner ? ' <span class="muted">' + p.owner + '</span>' : ''),
    'Group' + (p.group ? ' <span class="muted">' + p.group + '</span>' : ''),
    'Others'
  ];
  var grid = '<div class="pgrid"><span></span><span class="h">Read</span><span class="h">Write</span><span class="h">Execute</span>';
  for (var i = 0; i < 3; i++) {
    grid += '<span>' + labels[i] + '</span>' + p.rows[i].map(permBox).join('');
  }
  grid += '</div>';
  var specialNames = ['Set user ID', 'Set group ID', 'Sticky'];
  var special = '<div style="display:flex;gap:18px">';
  for (var j = 0; j < 3; j++) {
    special += '<span class="check">' + permBox(p.special[j]).replace('<span class="c">', '').replace(/<\/span>$/, '') + specialNames[j] + '</span>';
  }
  special += '</div>';
  var octal = field('Octal',
    '<span class="input" style="width:120px"><span class="mono">' + (p.octal || '<span class="ph">mixed</span>') + '</span></span>',
    p.octal ? 'Same as <span class="mono">chmod ' + p.octal + '</span>' : 'Boxes with a dash stay as they are on each item.');
  return grid + special + octal + (p.recursive || '');
}

screens.push({
  number: '2.12', file: '2.12-permissions.html', title: 'Permissions of a file', size: [1100, 640],
  description: 'Permissions… on one server file. The boxes and the octal field follow each other; Change sets the bits with one setstat.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', rights: true, bookmarks: true,
    remoteRows: rightsSelectedRows, remoteFoot: '12 items · 1 selected (418 B)',
    overlay: dialog({
      title: 'Permissions of index.php', subtitle: 'in <span class="mono small">/var/www/shop</span>', width: 440,
      icon: icon('lock', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: permissionsBody({
        rows: [['on', 'on', 'off'], ['on', 'off', 'off'], ['on', 'off', 'off']],
        owner: 'deploy', group: 'www-data', special: ['off', 'off', 'off'], octal: '0644'
      }),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Change</span>'
    })
  })
});

var recursivePart =
  '<div style="display:flex;flex-direction:column;gap:8px;padding-top:4px;border-top:1px solid #EFEEE8">' +
  '<div class="check" style="margin-top:8px"><span class="box on">' + icon('check', 12) + '</span>Also change everything inside the 2 folders</div>' +
  '<div style="display:flex;align-items:center;gap:10px;padding-left:24px"><div class="seg"><span class="on">Files and folders</span><span>Only files</span><span>Only folders</span></div></div>' +
  '<div class="hint" style="padding-left:24px">Links are not changed or followed.</div></div>';

var rightsThreeSelected = REMOTE_ROWS.map(function (row, index) {
  return index === 0 || index === 2 || index === 6 ? row.slice(0, 4).concat(['sel']) : row;
});

screens.push({
  number: '2.12b', file: '2.12b-permissions-many.html', title: 'Permissions of several items', size: [1100, 640],
  description: 'Permissions… on two folders and a file whose bits differ: a dash keeps each item\'s own bit; the folders can be changed with everything inside.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', rights: true, bookmarks: true,
    remoteRows: rightsThreeSelected, remoteFoot: '12 items · 3 selected (418 B)',
    overlay: dialog({
      title: 'Permissions of 3 items', subtitle: 'in <span class="mono small">/var/www/shop</span>', width: 460,
      icon: icon('lock', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: permissionsBody({
        rows: [['on', 'on', 'mixed'], ['on', 'mixed', 'mixed'], ['on', 'off', 'mixed']],
        owner: '', group: '', special: ['off', 'off', 'off'], octal: '', recursive: recursivePart
      }),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Change</span>'
    })
  })
});

screens.push({
  number: '2.12c', file: '2.12c-permissions-running.html', title: 'SFTP · Changing permissions', size: [1100, 640],
  description: 'A recursive permissions change runs: the remote footer counts the items done. The pane stays usable; the list refreshes when it ends.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', rights: true, bookmarks: true,
    remoteFoot: '<span class="spin" style="width:12px;height:12px"></span>Changing permissions… 340 of 1,204+ items'
  })
});

var bookmarksMenu = menu([
  ['/var/www/shop', '', '', '', true],
  ['/var/log/nginx', '', 'hov', 'folder'],
  ['/home/deploy/backups', '', '', 'folder'],
  ['/srv/storage/photos/2026/holiday', '', '', 'folder'],
  'sep',
  ['Remove this bookmark', 'Ctrl+D', '', 'x']
], 632, 51, 320);

screens.push({
  number: '2.13', file: '2.13-bookmarks.html', title: 'SFTP · Bookmarks', size: [1100, 640],
  description: 'The Bookmarks list of the remote pane, open. The current folder is bookmarked (check mark), so the last line reads "Remove this bookmark"; otherwise "Bookmark this folder". The local pane has the same list for local folders.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'empty', rights: true, bookmarks: 'remote', overlay: bookmarksMenu })
});

// The address bar while a path is typed: focus frame, the text and the caret. "/var/www/shop/"
// was typed, then Down twice chose "html" and put it in the bar.
var typedPath = '<div class="path path-edit">/var/www/shop/html<span class="caret"></span></div>';

// The suggestion list under the remote address bar: the folders of /var/www/shop (a link to a
// folder counts), "html" chosen with the arrow keys; the lines stay those of /var/www/shop/.
// At most 8 lines show; more scroll.
var suggestions = '<div class="menu suggest" role="listbox" aria-label="Folders">' +
  [['current', ''], ['html', ' hov'], ['logs', ''], ['uploads', '']].map(function (line) {
    return '<div class="mi' + line[1] + '" role="option">' + icon('folder', 14, '#6B6B66') + line[0] + '</div>';
  }).join('') + '</div>';

var SUGGEST_CSS = [
  ".path-edit{border:1.5px solid #2E54B8;box-shadow:0 0 0 3px #E8EEFB;padding:0 11px;color:#2B2B28}",
  ".caret{display:inline-block;width:1px;height:16px;background:#2B2B28;margin-left:1px}",
  ".menu.suggest{left:8px;top:74px;width:514px;font:12px 'Noto Sans Mono',monospace}"
].join('\n');

screens.push({
  number: '2.14', file: '2.14-path-suggestions.html', title: 'SFTP · Path suggestions', size: [1100, 640],
  description: 'A path is typed in the remote address bar: the list under it offers the folders of the folder typed so far that start with the last part (here all of /var/www/shop/). Tab completes; Up and Down choose a line and put it in the bar (here html), and typing / goes on into its folders; Enter or a click opens, Escape closes the list. The local pane has the same list for local folders.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + SUGGEST_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'empty', rights: true, remotePath: typedPath, remoteOverlay: suggestions })
});

// The local pane without the keyboard: its three selected rows and its cursor row (the last
// one) in grey; the remote pane has the keyboard, its cursor on the selected row.
var inactiveLocalRows = LOCAL_ROWS.map(function (row, index, rows) {
  if (row[4] !== 'sel') {
    return row;
  }
  var last = index === rows.length - 1 || rows[index + 1][4] !== 'sel';
  return row.slice(0, 4).concat([last ? 'sel off cur' : 'sel off']);
});
var activeRemoteRows = REMOTE_ROWS.map(function (row, index) {
  return index === 5 ? row.slice(0, 4).concat(['sel cur']) : row;
});

screens.push({
  number: '2.15', file: '2.15-inactive-pane.html', title: 'SFTP · Keyboard in the remote pane', size: [1100, 640],
  description: 'Tab moved the keyboard to the remote pane: its selected row has the blue fill and the blue cursor outline. The local pane keeps its selection and cursor row, drawn in grey (selection_inactive fill, selection_inactive_ink names, cursor_inactive outline), so the pane with the keyboard shows at a glance.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', localRows: inactiveLocalRows,
    remoteRows: activeRemoteRows, remoteFoot: '12 items · 1 selected (2.1 KB)'
  })
});

/**
 * Builds the two icon buttons of a queue row: Pause or Resume, then Cancel.
 * @param {boolean} paused - true for Resume.
 * @returns {string} HTML of the action cell.
 */
function pauseCancel(paused) {
  var first = paused
    ? '<span class="btn btn-t btn-i" style="width:24px" aria-label="Resume">' + icon('play', 12) + '</span>'
    : '<span class="btn btn-t btn-i" style="width:24px" aria-label="Pause">' + icon('pause', 12) + '</span>';
  return '<span style="display:flex;gap:4px">' + first + '<span class="btn btn-t btn-i" style="width:24px" aria-label="Cancel">' + icon('x', 12) + '</span></span>';
}

var pausedQueue = {
  jobs: [
    ['ok', 'IMG_20261124_181530.jpg', 1.0, '5.1 MB', '', 'Done', ''],
    ['run', 'VID_20261124_183001.mp4', 0.47, '212.4 MB', '9.8 MB/s', '11 s', pauseCancel(false), 'resumed at 64.0 MB'],
    ['wait', 'Holiday/ (37 of 128 files, tar stream)', 0.31, '612 MB', '', 'Paused', pauseCancel(true)],
    ['wait', 'backup-2026-12-08.sql.gz', 0.22, '1.2 GB', '', 'Paused', pauseCancel(true), '', 'download'],
    ['wait', 'Screenshots/ (42 files)', 0, '18.4 MB', '', 'Waiting', pauseCancel(false)]
  ],
  summary: '38 of 173 files · 2 paused · <span style="display:inline-block;width:90px" class="bar"><i style="width:22%"></i></span> 22 % · 9.8 MB/s',
  buttons: '<span class="btn btn-s">' + icon('pause', 14) + 'Pause all</span><span class="btn btn-s">Clear finished</span>'
};

screens.push({
  number: '2.1g', file: '2.1g-sftp-queue-paused.html', title: 'SFTP · Queue with paused transfers', size: [1100, 640],
  description: 'Rows paused by the user (Resume and Cancel buttons), a file that went on from where it stopped ("resumed at"), and Pause all in the header.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: pausedQueue })
});

var restoredQueue = {
  jobs: [
    ['wait', 'VID_20261124_183001.mp4', 0, '', '', 'Paused', pauseCancel(true), 'interrupted, 64.0 MB on the server'],
    ['wait', 'Holiday/', 0, '', '', 'Paused', pauseCancel(true), 'interrupted'],
    ['wait', 'backup-2026-12-08.sql.gz', 0, '', '', 'Paused', pauseCancel(true), 'interrupted, 264 MB on this PC', 'download']
  ],
  summary: '3 paused',
  buttons: '<span class="btn btn-s">' + icon('play', 14) + 'Resume all</span><span class="btn btn-s btn-off">Clear finished</span>'
};

var restoredBanner = '<div class="banner note-info" style="border:1px solid #E7E6E0">' + icon('info', 16, '#4E4E4A') +
  '<span><b style="font-weight:600">3 transfers to web-01 did not finish last time.</b> They go on from where they stopped.</span>' +
  '<span style="flex:1"></span><span class="btn btn-s">Discard</span><span class="btn btn-s btn-p">' + icon('play', 14) + 'Resume all</span></div>';

screens.push({
  number: '2.1h', file: '2.1h-sftp-restored.html', title: 'SFTP · Unfinished transfers from last time', size: [1100, 640],
  description: 'An SFTP window opened after PenSSH was closed or crashed with transfers left: the rows come back paused, and the banner offers Resume all or Discard (Discard asks first and removes the half-sent parts).',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: restoredQueue, banner: restoredBanner })
});

var countingQueue = {
  jobs: [
    ['ok', 'IMG_20261124_181530.jpg', 1.0, '5.1 MB', '', 'Done', ''],
    ['wait', 'Photos 2025/ (8,112 files)', 0, '14.2 GB', '', 'Waiting', pauseCancel(false)],
    ['err', 'Private/', 0, '', '', 'Failed', 'Retry', 'can\'t read folder: Permission denied'],
    ['wait', 'Holiday/', 'busy', '', '', '1,240 found', pauseCancel(false)],
    ['wait', 'Screenshots/', 0, '', '', 'Waiting', pauseCancel(false)]
  ],
  summary: 'Counting files… · 9,352 files found · <span style="display:inline-block;width:90px" class="bar busy"><i></i></span>',
  buttons: '<span class="btn btn-s">' + icon('pause', 14) + 'Pause all</span><span class="btn btn-s">Retry failed</span><span class="btn btn-s">Clear finished</span>'
};

screens.push({
  number: '2.1i', file: '2.1i-sftp-queue-counting.html', title: 'SFTP · Queue counting files', size: [1100, 640],
  description: 'Four folders were uploaded after an earlier upload had finished: a new batch. Every row of the batch is counted (and its tar choice made) before any of its files go. Photos 2025/ is counted and waits for the rest; Private/ could not be read and failed on its own; Holiday/ is being counted (sliding bar, files found so far); Screenshots/ waits for its turn. The summary has no percent yet: it says how many files were found, with a sliding bar. The done row of the earlier batch stays in the list but not in the summary.',
  css: SFTP_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: countingQueue })
});

screens.push({
  number: '1.1h', file: '1.1h-main-unfinished.html', title: 'Main window · Hosts, unfinished transfers', size: [900, 600],
  description: 'At start, when transfers of an earlier run did not finish: one button per host opens its SFTP window, where the rows wait paused (2.1h). The x hides the note until the next start.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    banner: '<div class="banner note-info" style="border:1px solid #E7E6E0">' + icon('info', 16, '#4E4E4A') +
      '<span>Transfers did not finish last time: web-01 (3), storage (1).</span><span style="flex:1"></span>' +
      '<span class="btn btn-t">Open web-01</span><span class="btn btn-t">Open storage</span>' +
      '<span class="btn btn-t btn-i" style="width:24px" aria-label="Close">' + icon('x', 12) + '</span></div>'
  })
});

// ---------------------------------------------------------------- milestone 11

screens.push({
  number: '1.7c', file: '1.7c-settings-set-up.html', title: 'Settings, other programs set up', size: [900, 600],
  description: 'Settings after Add to ~/.ssh/config and Add to PATH (milestone 11): both rows are green; the PATH row offers Remove from PATH.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Settings', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 560,
      body: settingsBody(false, true),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

/** The Settings dialog under a confirmation it opened (milestone 11). */
var SETTINGS_UNDER = dialog({
  title: 'Settings', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 560,
  body: settingsBody(false, false),
  foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
});

screens.push({
  number: '1.7f', file: '1.7f-settings-no-cli.html', title: 'Settings, debug build', size: [900, 600],
  description: 'Settings in a debug build, which never copies the penssh command (milestone 11; since milestone 17 a release build from source has the row like the zip): the PATH row says "Not available in this build" and has no button.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Settings', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 560,
      body: settingsBody(false, false, true),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.7g', file: '1.7g-settings-command-stale.html', title: 'Settings, the penssh command not updated', size: [900, 600],
  description: 'Settings when the penssh command is on PATH but PenSSH could not update its copy (milestone 17): here penssh-cli.exe is missing next to penssh.exe. The row stays On PATH with Remove from PATH; the amber line under it says why the copy is old. A copy that could not be written shows "The copy on PATH could not be updated: <reason>." the same way.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Settings', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 560,
      body: settingsBody(false, true, false, 'penssh-cli.exe is missing next to penssh.exe, so the copy on PATH is old.'),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Save</span>'
    })
  })
});

screens.push({
  number: '1.7d', file: '1.7d-add-include.html', title: 'Add PenSSH\'s hosts to ~/.ssh/config', size: [900, 600],
  description: 'Confirmation before PenSSH writes ~/.ssh/config (milestone 11): the exact two lines and where they go. Nothing else in the file changes.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: SETTINGS_UNDER + dialog({
      title: 'Add PenSSH\'s hosts to ~/.ssh/config?', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 500,
      body: '<div>PenSSH adds these two lines at the top of <span class="mono small">C:\\Users\\dev\\.ssh\\config</span> and changes nothing else:</div>' +
        '<div class="code"># PenSSH profiles. Run "penssh --help" to learn more.<br>Include "~/AppData/Local/penssh/ssh_config"</div>' +
        '<div class="hint">Then the ssh, scp and sftp of Windows know every PenSSH profile by its name (cmd, PowerShell, Windows Terminal). Git Bash runs its own ssh, which cannot use PenSSH: use <span class="mono">penssh ssh</span> there. A profile wins over a host of the same name further down. Delete the two lines to undo.</div>',
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Add</span>'
    })
  })
});

screens.push({
  number: '1.7e', file: '1.7e-add-path.html', title: 'Add the penssh command to PATH', size: [900, 600],
  description: 'Confirmation before PenSSH copies the penssh command into its own data folder and adds that folder to the user PATH (milestones 11 and 17). Here the folder an older PenSSH added (the cli folder of a 0.1.0 zip) is still on PATH, so a note names it with Remove old folder (only a folder PenSSH recorded when it added it; without one the note is left out).',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: SETTINGS_UNDER + dialog({
      title: 'Add the penssh command to PATH?', icon: icon('settings', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 460,
      body: '<div>PenSSH copies the penssh command into this folder and adds the folder to your user PATH (HKCU\\Environment):</div>' +
        '<div class="code">C:\\Users\\dev\\AppData\\Local\\penssh\\cli</div>' +
        '<div class="hint">Terminals and programs started after this find the penssh command. PenSSH updates the copy each time it starts. Nothing else changes.</div>' +
        // Milestones 11 and 17: a recorded folder of an older PenSSH, still on PATH.
        '<div class="small" style="color:#7A5200;display:flex;align-items:center;gap:6px">' + icon('warn', 12, '#E3AE34') +
        '<span>PATH still has the folder of an older PenSSH: <span class="mono">C:\\Users\\dev\\Apps\\PenSSH\\cli</span></span>' +
        '<span style="flex:1"></span><span class="btn btn-t">Remove old folder</span></div>',
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Add to PATH</span>'
    })
  })
});

/**
 * Builds the grey box of an access prompt (milestone 11, shape agreed by the owner): Program
 * (name, path, signer), Started by (the parent chain), Command (only through penssh ssh) and
 * Profile (a warning for root).
 * @param {object} a - command ('' when the request did not come through penssh ssh), profile,
 *   address, root (true for a root login), signed (false for "Not signed"), ended (true to mark
 *   an ended parent).
 * @returns {string} HTML of the box.
 */
function callerBox(a) {
  var signer = a.signed === false
    ? '<span style="color:#7A5200;display:inline-flex;align-items:center;gap:4px">' + icon('warn', 12, '#E3AE34') + 'Not signed</span>'
    : '<span class="muted">Signed by Anthropic, PBC</span>';
  var chain = a.ended
    ? 'ssh.exe ← bash.exe ← <span class="muted">(ended)</span>'
    : 'ssh.exe ← bash.exe ← claude.exe';
  var program = a.ended ? 'bash.exe' : 'claude.exe';
  var path = a.ended ? 'C:\\Program Files\\Git\\usr\\bin\\bash.exe' : 'C:\\Users\\dev\\.local\\bin\\claude.exe';
  var profile = '<span>' + a.profile + ' · <span class="mono">' + a.address + '</span></span>' +
    (a.root ? '<span style="color:#7A5200;display:inline-flex;align-items:center;gap:4px;margin-left:6px">' + icon('warn', 12, '#E3AE34') + 'logs in as root</span>' : '');
  // The process row tells two sessions of one program apart: id, start time, own command line.
  var process = 'PID ' + (a.pid || '4812') + ' · started ' + (a.started || '12:31:05') +
    '<span class="muted" style="display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">' + (a.cmdline || (a.ended ? 'bash -c "ssh storage df -h"' : 'claude --resume')) + '</span>';
  return '<div style="display:grid;grid-template-columns:80px minmax(0,1fr);gap:6px 10px;font-size:12px;background:#F5F4EF;border-radius:8px;padding:9px 12px;align-items:start">' +
    '<span class="muted">Program</span><span><b style="font-weight:600;font-size:13px">' + program + '</b><br><span class="mono" style="word-break:break-all">' + path + '</span><br>' + signer + '</span>' +
    '<span class="muted">Process</span><span class="mono">' + process + '</span>' +
    '<span class="muted">Started by</span><span class="mono">' + chain + '</span>' +
    (a.command ? '<span class="muted">Command</span><span class="mono" style="word-break:break-all">' + a.command + '</span>' : '') +
    '<span class="muted">Profile</span><span style="display:flex;align-items:center;flex-wrap:wrap">' + profile + '</span></div>';
}

/** The buttons of an access prompt: no button takes Enter by itself; Escape hides the dialog without answering. */
var ACCESS_FOOT = '<span class="btn btn-d">Deny</span><span style="flex:1"></span><span class="btn">Allow once</span><span class="btn btn-p">Allow for 1 hour</span><span class="btn">Allow until PenSSH closes</span>';

/** The same for a profile that logs in as root: Allow once is the primary button. */
var ACCESS_FOOT_ROOT = '<span class="btn btn-d">Deny</span><span style="flex:1"></span><span class="btn btn-p">Allow once</span><span class="btn">Allow for 1 hour</span><span class="btn">Allow until PenSSH closes</span>';

screens.push({
  number: '1.8', file: '1.8-access-key.html', title: 'A program asks to use a profile', size: [900, 600],
  description: 'ssh started by another program (here Claude Code) asks the agent to sign for a profile it is not allowed to use yet (milestone 11). The main window comes to the front, its taskbar button flashes and a Windows toast tells the user. ssh waits up to 60 s; the prompt then stays 10 more minutes and a late Allow counts for the next try. Escape hides the dialog without answering.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Allow access to web-01 (deploy)', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 600,
      body: callerBox({ command: 'uptime', profile: 'web-01', address: 'deploy@web-01.example.com' }) +
        '<div>It wants to log in with the key servers_ed25519.</div>',
      foot: ACCESS_FOOT
    })
  })
});

screens.push({
  number: '1.8b', file: '1.8b-access-key-locked.html', title: 'A program asks to use a profile whose key is locked', size: [900, 600],
  description: 'Not allowed yet and the key is locked (milestone 11): one combined prompt with the passphrase field; the Allow buttons unlock first and are off while the field is empty. Here the program is not signed, its parent has ended (Windows no longer names it) and the profile logs in as root, so Allow once is the primary button.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'none',
    overlay: dialog({
      title: 'Allow access to storage (root)', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 600,
      body: callerBox({ command: '', profile: 'storage', address: 'root@storage.example.net', root: true, signed: false, ended: true }) +
        '<div>It wants to log in with the key storage.ppk, which is locked.</div>' + unlockBody(''),
      foot: ACCESS_FOOT_ROOT
    })
  })
});

screens.push({
  number: '1.8c', file: '1.8c-access-password.html', title: 'A program asks for a password', size: [900, 600],
  description: 'penssh-askpass asks for the password of a password profile with no saved password (milestone 11). With a saved password only the buttons show.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Allow access to db-backup (backup)', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 600,
      body: callerBox({ command: 'ls /backups', profile: 'db-backup', address: 'backup@10.0.4.17' }) +
        '<div>It wants the password of this profile.</div>' +
        field('Password', '<span class="input focus" style="letter-spacing:2px">••••••••<span style="width:1px;height:16px;background:#2B2B28;margin-left:1px"></span></span>', '') +
        '<div class="check"><span class="box"></span>Remember in Windows Credential Manager</div>' +
        '<div class="hint" style="margin-top:-6px;padding-left:24px">Saved at once: PenSSH cannot see whether the login works. Forget it in Edit profile.</div>',
      foot: ACCESS_FOOT
    })
  })
});

screens.push({
  number: '1.8d', file: '1.8d-unlock-for-program.html', title: 'Passphrase for an allowed program', size: [900, 600],
  description: 'The program is allowed already but the key is locked (milestone 11): only the unlock prompt, naming the program and the profile. Under the title, the key file\'s path and type, as 1.6. After 60 s the request fails (penssh ssh exits with 8); the prompt stays 10 more minutes and a late unlock counts for the next try.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'none',
    overlay: dialog({
      title: 'Unlock servers_ed25519', icon: icon('unlock', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 440,
      subtitle: '<span class="mono small">~/.ssh/servers_ed25519</span> · ED25519',
      body: '<div>claude.exe wants to use this key for web-01.</div>' + unlockBody(''),
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">' + icon('unlock', 14) + 'Unlock</span>'
    })
  })
});

/**
 * Builds one card of the Access requests dialog (milestone 11): its own title, details, line
 * and buttons, so each request is answered on its own.
 * @param {string} title - the card's title.
 * @param {string} chip - extra chip HTML next to the title, or ''.
 * @param {string} box - the details box (callerBox).
 * @param {string} line - what it wants.
 * @param {string} note - a muted line under the box, or ''.
 * @returns {string} HTML of the card.
 */
function requestCard(title, chip, box, line, note) {
  return '<div style="border:1px solid #E7E6E0;border-radius:10px;padding:10px 12px;display:flex;flex-direction:column;gap:8px">' +
    '<div style="display:flex;align-items:center;gap:8px;font-weight:600">' + title + chip + '</div>' + box +
    '<div class="small">' + line + (note ? ' <span class="muted">' + note + '</span>' : '') + '</div>' +
    '<div style="display:flex;gap:6px"><span class="btn btn-s btn-d">Deny</span><span style="flex:1"></span><span class="btn btn-s">Allow once</span><span class="btn btn-s btn-p">Allow for 1 hour</span><span class="btn btn-s">Allow until PenSSH closes</span></div></div>';
}

screens.push({
  number: '1.8e', file: '1.8e-access-requests.html', title: 'Two access requests at once', size: [900, 600],
  description: 'Two AI sessions connect to two profiles at once (milestone 11): one Access requests dialog, one card per request in arrival order, each answered on its own; no Allow all. Grants are per (program, profile). Process id, start time and command line tell the sessions apart where they can, and one line says so when two cards come from the same program; more cards scroll. Escape hides the dialog; the requests keep waiting.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Access requests', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 600,
      subtitle: '2 requests are waiting. Answer each one; nothing here answers for the others.',
      body: '<div class="small muted" style="margin-top:-6px">Two requests come from claude.exe. If you cannot tell which session one is, deny it and ask the program to try again.</div>' +
        requestCard('Allow access to web-01 (deploy)', '<span class="chip" style="height:20px;font-weight:400">2 requests</span>',
          callerBox({ command: 'uptime', profile: 'web-01', address: 'deploy@web-01.example.com', pid: '4812', started: '12:31:05', cmdline: 'claude --resume' }),
          'It wants to log in with the key servers_ed25519.', '') +
        requestCard('Allow access to shop-staging (deploy)', '',
          callerBox({ command: '', profile: 'shop-staging', address: 'deploy@staging.shop.example.com:2222', pid: '9316', started: '12:40:52', cmdline: 'claude' }),
          'It wants to log in with the key servers_ed25519.', ''),
      foot: '<span class="small muted">Escape hides this dialog; the requests keep waiting.</span>'
    })
  })
});

screens.push({
  number: '1.8f', file: '1.8f-password-for-program.html', title: 'Password for an allowed program, refused', size: [900, 600],
  description: 'An allowed program\'s ssh asks for a password through penssh-askpass and none is saved (milestone 11): the password prompt names the program and the address. Shown here after the server refused the first password: the red line asks again, and Remember then replaces the saved one.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Password for db-backup', icon: icon('lock', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 440,
      body: '<div>claude.exe wants to log in to <span class="mono small">backup@10.0.4.17</span>.</div>' +
        '<div class="hint err" style="margin-top:-4px">The server did not accept the password. Type it again.</div>' +
        field('Password', '<span class="input focus" style="letter-spacing:2px"><span style="width:1px;height:16px;background:#2B2B28;margin-left:1px"></span></span>', '') +
        '<div class="check"><span class="box"></span>Remember in Windows Credential Manager</div>' +
        '<div class="hint" style="margin-top:-6px;padding-left:24px">Saved at once: PenSSH cannot see whether the login works. Forget it in Edit profile.</div>',
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">Log in</span>'
    })
  })
});

screens.push({
  number: '1.8g', file: '1.8g-access-stopped-waiting.html', title: 'Access prompt after the program stopped waiting', size: [900, 600],
  description: 'The program\'s ssh stopped waiting after 60 s (milestone 11): the prompt stays 10 more minutes with a line saying so, and an Allow now counts for the program\'s next try. While the dialog is up the status bar stays as it is; after Escape hid the dialog it names the waiting request and offers Open.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'single',
    overlay: dialog({
      title: 'Allow access to web-01 (deploy)', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 600,
      body: callerBox({ command: 'uptime', profile: 'web-01', address: 'deploy@web-01.example.com' }) +
        '<div>It wants to log in with the key servers_ed25519.</div>' +
        '<div class="note note-info">' + icon('info', 16, '#6B6B66') + '<div>The program stopped waiting. Your answer counts for its next try.</div></div>',
      foot: ACCESS_FOOT
    })
  })
});

/**
 * Builds one line of the Program access log.
 * @param {Array} l - [time, program, profile, what, result].
 * @returns {string} HTML of the line.
 */
function accessLine(l) {
  return '<div style="display:grid;grid-template-columns:64px 90px 90px minmax(0,1fr) 170px;gap:10px;align-items:center;height:28px;padding:0 10px;border-top:1px solid #EFEEE8;font-size:12px">' +
    '<span class="mono muted">' + l[0] + '</span><span>' + l[1] + '</span><span>' + l[2] + '</span>' +
    '<span style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis">' + l[3] + '</span>' +
    '<span style="color:' + (l[4] === 'denied' || l[4] === 'no answer' ? '#A3301F' : '#2B2B28') + '">' + l[4] + '</span></div>';
}

screens.push({
  number: '1.9', file: '1.9-program-access.html', title: 'Program access log', size: [900, 600],
  description: 'Program access, opened by Activity in the status bar or File > Program access… (milestone 11): every grant, denial and use of a key, a password or a host key dialog by another program, newest first, kept in memory only.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', keys: 'allowed',
    overlay: dialog({
      title: 'Program access', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 760,
      subtitle: 'Since PenSSH started. Nothing here is saved.',
      body: '<div style="border:1px solid #E7E6E0;border-radius:8px;overflow:hidden">' +
        '<div style="display:grid;grid-template-columns:64px 90px 90px minmax(0,1fr) 170px;gap:10px;align-items:center;height:28px;padding:0 10px;background:#F5F4EF;font-size:12px;color:#6B6B66;font-weight:500"><span>Time</span><span>Program</span><span>Profile</span><span>What</span><span>Result</span></div>' +
        [
          ['12:44:31', 'claude.exe', 'web-01', 'key servers_ed25519', 'used, allowed until 13:41'],
          ['12:42:10', 'codex.exe', 'db-backup', 'password', 'denied'],
          ['12:41:55', 'claude.exe', 'web-01', 'key servers_ed25519', 'allowed for 1 hour'],
          ['12:41:40', 'claude.exe', 'web-01', 'host key of web-01.example.com:22', 'trusted'],
          ['12:30:02', 'node.exe', 'storage', 'key storage.ppk', 'no answer']
        ].map(accessLine).join('') + '</div>',
      foot: '<span class="btn">Clear</span><span style="flex:1"></span><span class="btn btn-p">Close</span>'
    })
  })
});

/**
 * Builds the body of the host key dialog shown for another program (milestone 11), like 2.3 and
 * 2.3b with the line naming the program.
 * @param {boolean} changed - true for a changed key.
 * @returns {string} HTML of the body.
 */
function programHostKeyBody(changed) {
  var who = '<div class="small muted">claude.exe is connecting (<span class="mono">ssh.exe ← bash.exe ← claude.exe</span>).</div>';
  return who + (changed ? hostKeyChangedBody : hostKeyBody);
}

screens.push({
  number: '1.11', file: '1.11-program-host-key.html', title: 'Unknown host key for another program', size: [900, 600],
  description: 'ssh started by another program meets an unknown host key; PenSSH asks in its own dialog, the texts of 2.3 plus the line naming the program (milestone 11). ssh waits up to 60 s; the dialog then stays 10 more minutes and a late Trust counts for the next try. Cancel stops it.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'Trust this server?', icon: icon('shield', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 500,
      body: programHostKeyBody(false),
      foot: '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">Trust and connect</span>'
    })
  })
});

screens.push({
  number: '1.11b', file: '1.11b-program-host-key-changed.html', title: 'Changed host key for another program', size: [900, 600],
  description: 'The same for a changed host key, the texts of 2.3b plus the line naming the program (milestone 11). Cancel is the default.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '',
    overlay: dialog({
      title: 'The server\'s key has changed', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 500,
      body: programHostKeyBody(true),
      foot: '<span class="btn btn-d">Replace the saved key</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

// ---------------------------------------------------------------- milestone 12

// Compress and extract: a disabled segment, the name error and the hatched bar of a row whose
// end is not known.
var ARCHIVE_CSS = [
  ".seg .off{color:#A3A39D;background:#F7F6F1}",
  ".input.err{border:1.5px solid #C2372B}",
  ".hint.err{color:#A3301F}",
  ".bar.hatch{background-color:#EFEEE8;background-image:repeating-linear-gradient(-45deg,#B5B5AF 0 2px,transparent 2px 7px)}"
].join('\n');

REMOTE_RIGHTS['backup-2026-12-08.tar.gz'] = ['rw-r--r--', 'deploy'];

/**
 * The remote rows with an archive after robots.txt.
 * @param {number} selected - index of the selected row (the archive is 8).
 * @returns {Array} the rows.
 */
function archiveRemoteRows(selected) {
  var rows = REMOTE_ROWS.concat([['file', 'backup-2026-12-08.tar.gz', '48.2 MB', '2026-12-08 03:10']]);
  return rows.map(function (row, index) {
    return index === selected ? row.slice(0, 4).concat(['sel']) : row;
  });
}

var archiveMenu = menu([
  ['Open', 'Enter', '', 'file'],
  ['Open in terminal', '', '', 'terminal'],
  ['Download to D:\\Photos\\2026', '', '', 'download'],
  ['Download to…', '', '', 'download'],
  'sep',
  ['Cut', 'Ctrl+X', '', 'cut'],
  ['Copy', 'Ctrl+C', '', 'copy'],
  ['Paste', 'Ctrl+V', '', 'paste'],
  'sep',
  ['Compress…', '', '', 'archive'],
  ['Extract here', '', 'hov', 'archive'],
  ['Extract to…', '', '', 'archive'],
  'sep',
  ['Rename', 'F2', '', ''],
  ['Permissions…', '', '', 'lock'],
  ['Copy path', '', '', ''],
  'sep',
  ['Delete', 'Del', 'danger', 'trash']
], 760, 99, 236);

screens.push({
  number: '2.16', file: '2.16-archive-menu.html', title: 'SFTP · Right-click on an archive', size: [1100, 640],
  description: 'Right-click on a selected .tar.gz on the server (milestone 12): Extract here and Extract to… show only when every selected entry is a .zip, .tar, .tar.gz or .tgz file. The local pane has the same three lines.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', overlay: archiveMenu, localRows: greyLocalRows,
    remoteRows: archiveRemoteRows(8), remoteFoot: '13 items · 1 selected (48.2 MB)'
  })
});

/**
 * Builds the body of the Compress dialog.
 * @param {object} c - name (HTML inside the input), error (text or ''), zip and tarGz ('on',
 *   '' or 'off'), hint (the format hint).
 * @returns {string} HTML of the body.
 */
function compressBody(c) {
  var input = '<span class="input ' + (c.error ? 'err' : 'focus') + '"><span>' + c.name + '</span></span>';
  var nameField = '<div class="field"><label>Archive name</label>' + input +
    (c.error ? '<div class="hint err">' + c.error + '</div>' : '') + '</div>';
  var format = '<div class="seg" style="align-self:flex-start"><span class="' + c.zip + '">.zip</span>' +
    '<span class="' + c.tarGz + '">.tar.gz</span></div>';
  return nameField + field('Format', format, c.hint);
}

screens.push({
  number: '2.17', file: '2.17-compress.html', title: 'Compress', size: [1100, 640],
  description: 'Compress… on three local files (milestone 12). The name is free in the folder and its part before the extension is selected; .zip is the default on this PC, .tar.gz on the server. Choosing a format changes the extension. The archive is made in the same folder and shows as a row in the Queue tab.',
  css: SFTP_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty',
    overlay: dialog({
      title: 'Compress 3 files', subtitle: 'in D:\\Photos\\2026', width: 440,
      icon: icon('archive', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: compressBody({
        name: '<span style="background:#C9D6F5">2026</span>.zip', error: '', zip: 'on', tarGz: '',
        hint: 'Windows opens .zip files by itself.'
      }),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Compress</span>'
    })
  })
});

screens.push({
  number: '2.17b', file: '2.17b-compress-remote.html', title: 'Compress on the server', size: [1100, 640],
  description: 'Compress… on a server folder when zip is not installed there (the .zip choice is off) and the typed name already exists (Compress is off until the name is free).',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', localRows: greyLocalRows,
    remoteRows: archiveRemoteRows(0), remoteFoot: '13 items · 1 selected',
    overlay: dialog({
      title: 'Compress html', subtitle: 'in <span class="mono small">/var/www/shop</span>', width: 440,
      icon: icon('archive', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: compressBody({
        name: 'backup-2026-12-08.tar.gz', error: 'backup-2026-12-08.tar.gz already exists in this folder.',
        zip: 'off', tarGz: 'on',
        hint: '.zip needs zip on the server, which was not found. .tar.gz keeps permissions and links.'
      }),
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p btn-off" style="background:#FFFFFF">Compress</span>'
    })
  })
});

var extractToBody = field('Into folder',
  '<span class="input focus"><span class="mono small">/var/www/shop/<span style="background:#C9D6F5">backup-2026-12-08</span></span></span>',
  'The folder is made when it does not exist. Files that already exist there are kept, never replaced.');

screens.push({
  number: '2.18', file: '2.18-extract-to.html', title: 'Extract to', size: [1100, 640],
  description: 'Extract to… on a server archive (milestone 12): the folder starts as the archive\'s name without its extension, in the pane\'s folder, with that name selected. A typed name without a slash is a folder of the pane\'s folder. The local pane\'s dialog is the same with a Windows path.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', localRows: greyLocalRows,
    remoteRows: archiveRemoteRows(8), remoteFoot: '13 items · 1 selected (48.2 MB)',
    overlay: dialog({
      title: 'Extract backup-2026-12-08.tar.gz', subtitle: 'in <span class="mono small">/var/www/shop</span>', width: 460,
      icon: icon('archive', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: extractToBody,
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Extract</span>'
    })
  })
});

var cancelOnly = '<span class="btn btn-t btn-i" style="width:24px" aria-label="Cancel">' + icon('x', 12) + '</span>';

var archiveQueue = {
  jobs: [
    ['run', 'Compress to Holiday.zip (37 of 128 files)', 0.31, '612 MB', '42 MB/s', '10 s', cancelOnly, '', 'archive'],
    ['run', 'Extract backup-2026-12-08.tar.gz (1,204 files)', null, '48.2 MB', '', 'Extracting…', cancelOnly, 'on the server', 'archive'],
    ['ok', 'Extract site.zip (86 files)', 1.0, '3.4 MB', '', 'Done', '', 'kept 3 files that already existed', 'archive'],
    ['err', 'Compress to logs.tar.gz', 0.4, '1.1 GB', '', 'Failed', 'Retry', 'on the server · No space left on device', 'archive'],
    ['run', 'IMG_20261124_181611.jpg', 0.64, '4.9 MB', '3.2 MB/s', '1 s', pauseCancel(false)]
  ],
  summary: '0 of 1 file · <span style="display:inline-block;width:90px" class="bar"><i style="width:64%"></i></span> 64 % · 3.2 MB/s',
  buttons: '<span class="btn btn-s">' + icon('pause', 14) + 'Pause all</span><span class="btn btn-s">Retry failed</span><span class="btn btn-s">Clear finished</span>'
};

screens.push({
  number: '2.19', file: '2.19-sftp-queue-archives.html', title: 'SFTP · Queue with compress and extract rows', size: [1100, 640],
  description: 'Compress and extract jobs are Queue rows with the archive icon (milestone 12): a local compress with its time left, an extract on the server whose end is not known (hatched bar, file count only), a done extract that kept existing files, a failed compress with Retry, next to an upload. Archive rows have Cancel only (no Pause); they stay out of the summary, which counts the files of the transfers.',
  css: SFTP_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: archiveQueue })
});

// ---------------------------------------------------------------- milestone 13

// Cut rows are drawn faded until they are pasted or the clipboard changes.
var PASTE_CSS = ".row.cut .nm{opacity:.5}";

var pasteClashBody =
  '<div>These items are already in the folder:</div>' +
  '<div class="code" style="display:flex;flex-direction:column;gap:2px">index.php<br>robots.txt</div>' +
  '<div style="display:flex;flex-direction:column;gap:8px">' +
  '<div class="check"><span class="radio on"></span>Keep both <span class="muted">(paste them as index (1).php, robots (1).txt)</span></div>' +
  '<div class="check"><span class="radio"></span>Skip them <span class="muted">(paste the other item only)</span></div></div>' +
  '<div class="hint">Paste never replaces a file or folder. To replace them, delete them first.</div>';

screens.push({
  number: '2.20', file: '2.20-paste-exists.html', title: 'Paste: items already exist', size: [1100, 640],
  description: 'Paste into a folder that already has some of the names (milestone 13): asked once, before anything is copied or moved. Keep both is the default; Paste never replaces. Pasting into the same folder the items came from needs no question: copies get free names.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', localRows: greyLocalRows,
    remotePath: '<div class="path"><a>/</a><a>var</a><span class="slash">/</span><a>www</a><span class="slash">/</span><a>backup</a></div>',
    overlay: dialog({
      title: '2 items already exist', subtitle: 'in <span class="mono small">/var/www/backup</span>', width: 460,
      icon: icon('paste', 20, '#2E54B8'), iconBg: '#E8EEFB',
      body: pasteClashBody,
      foot: '<span style="flex:1"></span><span class="btn">Cancel</span><span class="btn btn-p">Paste</span>'
    })
  })
});

var cutRemoteRows = REMOTE_ROWS.map(function (row, index) {
  return index === 6 || index === 7 ? row.slice(0, 4).concat(['cut']) : row;
});

var pasteCancel = '<span class="btn btn-t btn-i" style="width:24px" aria-label="Cancel">' + icon('x', 12) + '</span>';

var pasteQueue = {
  jobs: [
    ['run', 'Copy 3 items to /var/www/backup (1 of 3 items)', 0.33, '2.6 KB', '', 'Copying…', pasteCancel, 'on the server', 'copy'],
    ['run', 'Move Holiday/ to E:\\Backup (37 of 128 files)', 0.29, '612 MB', '88 MB/s', '5 s', pasteCancel, '', 'arrowRight'],
    ['ok', 'Copy IMG_20261124_181530.jpg to D:\\Photos\\2026', 1.0, '5.1 MB', '', 'Done', '', 'pasted as IMG_20261124_181530 (1).jpg', 'copy'],
    ['err', 'Move logs/ to /srv/archive', 0.0, '', '', 'Failed', 'Retry', 'on the server · Permission denied · logs/ was not removed', 'arrowRight'],
    ['run', 'IMG_20261124_181744.jpg', 0.64, '5.3 MB', '3.2 MB/s', '1 s', pauseCancel(false), 'moved: removed from this PC when done']
  ],
  summary: '0 of 1 file · <span style="display:inline-block;width:90px" class="bar"><i style="width:64%"></i></span> 64 % · 3.2 MB/s',
  buttons: '<span class="btn btn-s">' + icon('pause', 14) + 'Pause all</span><span class="btn btn-s">Retry failed</span><span class="btn btn-s">Clear finished</span>'
};

screens.push({
  number: '2.21', file: '2.21-sftp-queue-paste.html', title: 'SFTP · Cut rows and paste jobs in the Queue', size: [1100, 640],
  description: 'Milestone 13: index.php and robots.txt are cut (faded) and wait for a paste. Pastes in the same pane are Queue rows with Cancel only: a copy on the server (counted by items), a move between two drives of this PC, a copy into the same folder under a free name, a failed move that left its source. A cut pasted into the other pane is an upload or download whose sources are removed when it is done.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + PASTE_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: pasteQueue, remoteRows: cutRemoteRows,
    clipboard: { kind: 'cut', text: '2 items cut on the server' } })
});

screens.push({
  number: '2.21b', file: '2.21b-sftp-clipboard-copied.html', title: 'SFTP · Copied items in the status bar', size: [1100, 640],
  description: 'Milestone 13: three items copied on this PC (here or in Explorer) wait for a paste. The status bar says what is on the clipboard and where it came from; the × button empties it. Copied rows get no mark.',
  css: SFTP_CSS + "\n" + RIGHTS_CSS + "\n" + PASTE_CSS,
  body: sftpWindow({ status: 'connected', clipboard: { kind: 'copy', text: '3 items copied on this PC' } })
});

// ---------------------------------------------------------------- milestone 16

// Delete on the server: two folders and a file selected in the remote pane.
var deleteRemoteRows = REMOTE_ROWS.map(function (row, index) {
  return index === 1 || index === 2 || index === 6 ? row.slice(0, 4).concat(['sel']) : row;
});

var deleteRemoteBody =
  '<div>These items are deleted from the server:</div>' +
  '<div class="code" style="display:flex;flex-direction:column;gap:2px">logs<br>uploads<br>index.php</div>' +
  '<div class="hint" style="color:#A3301F">Folders are deleted with everything in them.</div>' +
  '<div class="hint">From /var/www/shop. Remote files cannot be restored after deleting.</div>';

screens.push({
  number: '2.7b', file: '2.7b-delete-remote.html', title: 'Delete on the server', size: [1100, 640],
  description: 'Milestone 16: the one confirmation before a delete on the server. When the selection holds a folder (not a link to one), the red line says folders go with everything in them. Cancel is the default. A selection with a folder, or of more than 100 items, then runs as a Queue row (2.22).',
  css: SFTP_CSS + "\n" + RIGHTS_CSS,
  body: sftpWindow({
    status: 'connected', bottom: 'empty', localRows: greyLocalRows, remoteRows: deleteRemoteRows,
    remoteFoot: '8 items · 3 selected (418 B)',
    overlay: dialog({
      title: 'Delete 3 items?', icon: icon('trash', 20, '#C2372B'), iconBg: '#FBEAE7', width: 420,
      body: deleteRemoteBody,
      foot: '<span class="btn btn-dp">Delete</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  })
});

var deleteQueue = {
  jobs: [
    ['run', 'Delete logs/ in /var/www/shop (4,210 of 10,312 items)', 0.41, '', '', 'Deleting…', cancelOnly, 'on the server', 'trash'],
    ['err', 'Delete uploads/ in /var/www/shop (6,402 of 10,340 items)', 0.62, '', '', 'Failed', '', 'on the server · uploads/2026/a.jpg: Permission denied', 'trash'],
    ['stop', 'Delete releases/ in /var/www/shop (3,870 of 10,455 items)', 0.37, '', '', 'Cancelled', '', 'on the server · stopped after 3,870 items; what was deleted stays deleted', 'trash'],
    ['run', 'Delete cache/ in /srv/app (1,980 items deleted)', null, '', '', 'Deleting…', cancelOnly, 'on the server · over SFTP', 'trash'],
    ['wait', 'Delete 3 items in /var/www/shop', 0, '', '', 'Checking…', cancelOnly, 'on the server', 'trash'],
    ['ok', 'Delete old-backups/ in /var/www/shop (52,118 items)', 1.0, '', '', 'Done', '', 'on the server', 'trash']
  ],
  summary: '1 of 6 done · 1 failed',
  buttons: '<span class="btn btn-s">Clear finished</span>'
};

screens.push({
  number: '2.22', file: '2.22-sftp-queue-delete.html', title: 'SFTP · Delete jobs in the Queue', size: [1100, 640],
  description: 'Milestone 16: deletes on the server are Queue rows with the trash icon and Cancel only, never Retry (owner, 2026-12-15). With rm and find on the server the bar counts deleted items against the total; over SFTP (no rm) the bar is hatched and the name counts what is gone. A failed row names the item and the reason; a cancelled row stays, grey, and says what was deleted stays deleted. To finish either, delete again from the pane. Delete rows have no size or speed.',
  css: SFTP_CSS + "\n" + ARCHIVE_CSS,
  body: sftpWindow({ status: 'connected', bottom: 'queue', queue: deleteQueue })
});

// ---------------------------------------------------------------- milestone 19

/**
 * Builds a banner of the Hosts page about an update.
 * @param {string} kind - 'info', 'ok' or 'err'.
 * @param {string} title - bold first sentence.
 * @param {string} detail - the rest.
 * @param {string} button - label of the button, or ''.
 * @returns {string} HTML of the banner.
 */
function updateBanner(kind, title, detail, button) {
  var looks = {
    info: ['note-info" style="border:1px solid #E7E6E0', 'download', '#4E4E4A'],
    ok: ['note-ok', 'check', '#267A4A'],
    err: ['note-err', 'warn', '#C2372B']
  };
  var look = looks[kind];
  return '<div class="banner ' + look[0] + '">' + icon(look[1], 16, look[2]) +
    '<span><b style="font-weight:600">' + title + '</b> ' + detail + '</span><span style="flex:1"></span>' +
    (button ? '<span class="btn btn-t">' + button + '</span>' : '') +
    '<span class="btn btn-t btn-i" style="width:24px;background:transparent;border-color:transparent" aria-label="Dismiss">' + icon('x', 14, look[2]) + '</span></div>';
}

/**
 * Builds the Updates dialog over the main window.
 * @param {string} body - HTML between the version line and the daily check box.
 * @param {string} foot - HTML of the buttons.
 * @returns {string} HTML of the window.
 */
function updatesWindow(body, foot) {
  return mainWindow({
    search: '',
    overlay: dialog({
      title: 'Updates', icon: icon('download', 20, '#2E54B8'), iconBg: '#E8EEFB', width: 460,
      body: '<div class="muted">You have PenSSH 0.7.0.</div>' + body +
        '<div class="check"><span class="box on">' + icon('check', 12) + '</span>Check for updates once a day</div>',
      foot: foot
    })
  });
}

var RELEASE_LINK = '<a style="color:#2E54B8;font-size:12px">What\'s new on GitHub</a>';

screens.push({
  number: '1.1k', file: '1.1k-main-update.html', title: 'Main window · Hosts, update available', size: [900, 600],
  description: 'Milestone 19: a check found a newer release. Update… opens the Updates dialog (1.12b); nothing is downloaded before that. The x hides the banner for this version. Once the update is downloaded the banner reads "PenSSH 0.8.0 is ready to install." with Restart….',
  css: MAIN_CSS,
  body: mainWindow({ search: '', banner: updateBanner('info', 'PenSSH 0.8.0 is available.', 'You have 0.7.0.', 'Update…') })
});

screens.push({
  number: '1.1l', file: '1.1l-main-help-menu.html', title: 'Main window · Help menu', size: [900, 600],
  description: 'The Help menu with Check for updates… (milestone 19), which opens the Updates dialog and checks at once.',
  css: MAIN_CSS,
  body: mainWindow({
    search: '', menuOpen: true,
    overlay: menu([['Check for updates…', '', '', 'download'], ['About PenSSH', '', '', 'info']], 45, 30, 200)
  })
});

screens.push({
  number: '1.1m', file: '1.1m-main-updated.html', title: 'Main window · Hosts, updated', size: [900, 600],
  description: 'Milestone 19: the first start after an update. The note stays until the x or the next start. All keys are locked, so there is no status bar.',
  css: MAIN_CSS,
  body: mainWindow({ search: '', keys: 'none', banner: updateBanner('ok', 'PenSSH was updated to 0.8.0.', '', 'What\'s new') })
});

screens.push({
  number: '1.1n', file: '1.1n-main-update-undone.html', title: 'Main window · Hosts, update undone', size: [900, 600],
  description: 'Milestone 19: the new version did not start, so the old one put its files back and started again. The daily check does not offer that version again; Help > Check for updates… still does.',
  css: MAIN_CSS,
  body: mainWindow({ search: '', keys: 'none', banner: updateBanner('err', 'PenSSH 0.8.0 did not start.', 'PenSSH 0.7.0 is back. PenSSH 0.8.0 ended with exit code 3.', 'Release page') })
});

screens.push({
  number: '1.1o', file: '1.1o-main-update-stuck.html', title: 'Main window · Hosts, an earlier update needs help', size: [900, 600],
  description: 'Milestone 19: a later start after an undo that could not put every file back. The red banner names the files and stays above the one about a newer version; the x hides it until the next start. At the first start after the undo the sentences are part of 1.1n.',
  css: MAIN_CSS,
  body: mainWindow({ search: '', keys: 'none', banner: updateBanner('err', 'An earlier update needs your help.', 'Could not put penssh-cli.exe back: the file is in use. Rename penssh-cli.exe.old to penssh-cli.exe by hand.', '') + updateBanner('info', 'PenSSH 0.8.0 is available.', 'You have 0.7.0.', 'Update…') })
});

screens.push({
  number: '1.12', file: '1.12-updates.html', title: 'Updates, nothing newer', size: [900, 600],
  description: 'Milestone 19: the Updates dialog after a check that found nothing newer. The check box saves at once. Close is the default.',
  css: MAIN_CSS,
  body: updatesWindow(
    '<div class="note note-ok">' + icon('check', 16, '#267A4A') + '<div>This is the newest version. Last checked 2026-12-23 14:05.</div></div>',
    '<span class="btn">Check now</span><span style="flex:1"></span><span class="btn btn-p">Close</span>')
});

screens.push({
  number: '1.12b', file: '1.12b-updates-available.html', title: 'Updates, a newer version', size: [900, 600],
  description: 'Milestone 19: a newer version. Download gets the zip and checks it; PenSSH stays usable and restarts only after another click (1.12d).',
  css: MAIN_CSS,
  body: updatesWindow(
    '<div style="display:flex;align-items:baseline;gap:10px"><b style="font-weight:600">PenSSH 0.8.0 is available</b><span class="muted small">9.9 MB</span><span style="flex:1"></span>' + RELEASE_LINK + '</div>' +
    '<div class="hint">PenSSH downloads it from GitHub, checks it, and asks before it restarts.</div>',
    '<span style="flex:1"></span><span class="btn">Later</span><span class="btn btn-p">' + icon('download', 14) + 'Download</span>')
});

screens.push({
  number: '1.12c', file: '1.12c-updates-downloading.html', title: 'Updates, downloading', size: [900, 600],
  description: 'Milestone 19: the download. Hide closes the dialog and the download goes on; Cancel drops it. After the last byte the line reads "Checking the download…". A check with no answer yet has the same shape: a spinner and "Checking for updates…".',
  css: MAIN_CSS,
  body: updatesWindow(
    '<div style="display:flex;flex-direction:column;gap:6px"><div style="display:flex"><span>Downloading PenSSH 0.8.0…</span><span style="flex:1"></span><span class="muted">4.2 MB of 9.9 MB</span></div>' +
    '<div style="height:6px;border-radius:3px;background:#EFEEE8;overflow:hidden"><i style="display:block;height:100%;width:42%;background:#2E54B8"></i></div></div>',
    '<span class="btn">Cancel</span><span style="flex:1"></span><span class="btn btn-p">Hide</span>')
});

screens.push({
  number: '1.12d', file: '1.12d-updates-ready.html', title: 'Updates, ready to install', size: [900, 600],
  description: 'Milestone 19: downloaded and checked. Restart now replaces the files and restarts PenSSH; with SFTP windows open 1.5c or 1.5d asks first. While the files are replaced both buttons are off and Restart now reads "Installing…".',
  css: MAIN_CSS,
  body: updatesWindow(
    '<div><b style="font-weight:600">PenSSH 0.8.0 is ready to install</b></div>' +
    '<div class="note note-info" style="font-size:12px">' + icon('info', 16, '#6B6B66') + '<div>Restarting locks every key, and programs ask again before they use a profile. Terminals that are already connected stay open.</div></div>' +
    '<div class="hint">If you quit PenSSH before restarting here, the update is downloaded again next time.</div>',
    '<span style="flex:1"></span><span class="btn">Later</span><span class="btn btn-p">Restart now</span>')
});

screens.push({
  number: '1.12e', file: '1.12e-updates-failed.html', title: 'Updates, failed', size: [900, 600],
  description: 'Milestone 19: a check, download or install that failed, with the reason. Nothing was changed. Release page opens the release on GitHub. Try again repeats the step that failed.',
  css: MAIN_CSS,
  body: updatesWindow(
    '<div class="note note-err">' + icon('warn', 16, '#C2372B') + '<div><b style="font-weight:600">PenSSH 0.8.0 was not installed.</b> The download does not match the SHA-256 that GitHub gives for it, so it was thrown away.</div></div>',
    '<span class="btn">Release page</span><span style="flex:1"></span><span class="btn">Close</span><span class="btn btn-p">Try again</span>')
});

/**
 * Builds the question before the restart of an update.
 * @param {string} body - HTML of the body.
 * @returns {string} HTML of the window.
 */
function restartWindow(body) {
  return mainWindow({
    search: '',
    overlay: dialog({
      title: 'Restart PenSSH to update?', icon: icon('warn', 20, '#C2372B'), iconBg: '#FBEAE7', width: 440,
      body: body,
      foot: '<span class="btn btn-dp">Restart</span><span style="flex:1"></span><span class="btn btn-p">Cancel</span>'
    })
  });
}

screens.push({
  number: '1.5c', file: '1.5c-restart-busy.html', title: 'Restart for an update with transfers running', size: [900, 600],
  description: 'Milestone 19: 1.5 for Restart now of an update, with its own title, button and hint. Cancel is the default and keeps the downloaded update.',
  css: MAIN_CSS,
  body: restartWindow(quitBody.replace('Quitting pauses', 'Restarting pauses'))
});

screens.push({
  number: '1.5d', file: '1.5d-restart-open.html', title: 'Restart for an update with SFTP windows open', size: [900, 600],
  description: 'Milestone 19: 1.5b for Restart now of an update. The SFTP windows are not opened again after the restart. Cancel is the default.',
  css: MAIN_CSS,
  body: restartWindow('<div>These SFTP windows are open:</div>' +
    '<div class="code" style="display:flex;flex-direction:column;gap:2px">web-01<br>storage</div>' +
    '<div class="hint">Restarting closes them.</div>')
});

// The list is 680 points tall in a 491-point page: the bar's handle takes the same share of the page.
var LONG_LIST_CSS = [
  ".content{position:relative;overflow:hidden;padding-bottom:0}",
  ".card{flex:none}",
  ".fade{position:absolute;left:0;right:0;bottom:0;height:32px;background:linear-gradient(to top,rgba(252,251,248,.95),rgba(252,251,248,0))}",
  ".bar{position:absolute;top:0;right:4px;width:4px;height:355px;border-radius:2px;background:rgba(43,43,40,.35)}"
].join('\n');

screens.push({
  number: '1.1p', file: '1.1p-main-long-list.html', title: 'Main window · Hosts, list longer than the window', size: [900, 600],
  description: 'Hosts page with more hosts than fit. The list runs from the toolbar (or the last banner) to the status bar and fades out at an edge that hides more rows; there is no fade at the start and the end of the list, where the 12-point gap shows. A thin scroll bar in the right gutter always shows while the list does not fit; it gets darker with the pointer over the list and wider with the pointer on the bar.',
  css: MAIN_CSS + '\n' + LONG_LIST_CSS,
  body: mainWindow({ search: '', columns: { long: true } })
});

// ---------------------------------------------------------------- write

/**
 * Builds index.html: every screen on one page, each in an iframe with its own HTML inlined
 * (srcdoc), so the overview works where a page may not load other local files.
 * @returns {string} the HTML file.
 */
function overviewPage() {
  var sections = '';
  for (var i = 0; i < screens.length; i++) {
    var s = screens[i];
    var html = page(s).split('&').join('&amp;').split('"').join('&quot;');
    sections += '<section><h2>' + s.number + ' · ' + s.title + ' <a href="' + s.file + '">' + s.file + '</a></h2>' +
      '<p>' + s.description + '</p>' +
      '<iframe width="' + s.size[0] + '" height="' + s.size[1] + '" srcdoc="' + html + '"></iframe></section>\n';
  }
  return '<!doctype html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n<title>PenSSH design screens</title>\n' +
    '<!-- Built by design/build-screens.js: all screens on one page. -->\n<style>\n' +
    "@font-face{font-family:'Noto Sans';src:url('../../crates/app/assets/fonts/NotoSans-Regular.ttf') format('truetype');font-weight:400 500}\n" +
    "@font-face{font-family:'Noto Sans';src:url('../../crates/app/assets/fonts/NotoSans-SemiBold.ttf') format('truetype');font-weight:600 800}\n" +
    "body{margin:0;padding:24px;background:#EFEEE8;font:13px 'Noto Sans',sans-serif;color:#2B2B28}\n" +
    'h1{font-size:20px;margin:0 0 4px}\nh2{font-size:15px;margin:0 0 2px}\nh2 a{font-weight:400;font-size:12px;color:#2E54B8;margin-left:8px}\n' +
    'p{margin:0 0 8px;color:#6B6B66}\nsection{margin-top:28px}\niframe{display:block;border:1px solid #D9D8D1;background:#FFFFFF}\n' +
    '</style>\n</head>\n<body>\n<h1>PenSSH design screens</h1>\n<p>' + screens.length + ' screens. The list with the Rust files that draw them is in design/INDEX.md.</p>\n' +
    sections + '</body>\n</html>\n';
}

for (var i = 0; i < screens.length; i++) {
  var target = path.join(outDir, screens[i].file);
  fs.writeFileSync(target, page(screens[i]));
  console.log('wrote ' + target);
}
fs.writeFileSync(path.join(outDir, 'index.html'), overviewPage());
console.log('wrote ' + path.join(outDir, 'index.html'));
