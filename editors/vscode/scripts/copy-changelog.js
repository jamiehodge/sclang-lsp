// Copy the repository's CHANGELOG.md beside package.json, for vsce.
//
// The Marketplace and Open VSX show it as the extension's Changelog tab. vsce
// only reads a changelog from the extension's own directory, and the server and
// the extension share one history, so this copies it rather than keeping a
// second file. The copy is ignored by git.

const fs = require('fs');
const path = require('path');

const from = path.join(__dirname, '..', '..', '..', 'CHANGELOG.md');
const to = path.join(__dirname, '..', 'CHANGELOG.md');
fs.copyFileSync(from, to);
console.log(`copied ${path.relative(process.cwd(), from)} -> ${path.relative(process.cwd(), to)}`);
