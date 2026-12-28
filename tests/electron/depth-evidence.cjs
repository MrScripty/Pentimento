const assert = require('node:assert/strict');

function inspectReadyDepth(state) {
    assert.equal(state.disabled, false, 'The WebGL depth pipeline must be ready');
    assert.equal(state.pressed, 'false', 'Depth must start off');
    assert.equal(state.describedBy, 'depth-view-status');
    assert.equal(state.statusHidden, true, 'A ready control must clear the waiting message');
    assert.equal(state.status, '');
    return state;
}

module.exports = { inspectReadyDepth };
