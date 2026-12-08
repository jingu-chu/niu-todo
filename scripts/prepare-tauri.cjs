const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..');
const output = path.join(root, 'dist', 'tauri-web');
const html = fs.readFileSync(path.join(root, 'index.html'), 'utf8');
const bridge = fs.readFileSync(path.join(root, 'src-tauri', 'bridge.js'), 'utf8');
if (!html.includes('<script>')) throw new Error('无法识别工作台的脚本入口。');

function withIpcPolicy(page) {
  return page.replace("default-src 'none';", "default-src 'none'; connect-src ipc: http://ipc.localhost;");
}

fs.mkdirSync(output, { recursive: true });
fs.writeFileSync(path.join(output, 'index.html'), withIpcPolicy(html)
  .replace('<body>', '<body inert>')
  .replace('<script>', () => '<script>\n' + bridge + '\n</script>\n<script>'));
const reminder = fs.readFileSync(path.join(root, 'desktop', 'reminder.html'), 'utf8');
fs.writeFileSync(path.join(output, 'reminder.html'), withIpcPolicy(reminder));
