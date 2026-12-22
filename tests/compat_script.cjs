const fs = require('node:fs');
module.exports = (...files) => {
    const helper = require.resolve('../src/engine/document_changes.js');
    return '(() => {\n' + [helper,...files].map(file=>fs.readFileSync(file,'utf8')).join('\n') + '\n})();';
};
