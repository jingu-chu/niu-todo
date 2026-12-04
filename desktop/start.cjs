const { spawn } = require('node:child_process');
const path = require('node:path');

// WorkBuddy and some development shells export ELECTRON_RUN_AS_NODE for Node tooling.
// The desktop app must start Electron itself, so remove the override for this child process.
delete process.env.ELECTRON_RUN_AS_NODE;

const projectRoot = path.join(__dirname, '..');
const electron = require('electron');
const child = spawn(electron, [projectRoot, ...process.argv.slice(2)], {
  cwd: projectRoot,
  stdio: 'inherit',
  windowsHide: false
});

child.on('close', (code, signal) => {
  if (code === null) {
    console.error(electron, 'exited with signal', signal);
    process.exit(1);
  }
  process.exit(code);
});
