// Fail closed even for browser background traffic, before a page/context exists.
const net = require('node:net');
exports.launchOfflineBrowser = async (chromium, options) => {
  const sockets = new Set();
  const deny = net.createServer(socket => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
    socket.on('error', () => {});
    socket.setTimeout(1000, () => socket.destroy());
    socket.once('data', () => socket.end('HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'));
  });
  await new Promise((resolve, reject) => { deny.once('error', reject); deny.listen(0, '127.0.0.1', resolve); });
  const stop = async () => {
    for (const socket of sockets) socket.destroy();
    await new Promise(resolve => deny.close(resolve));
  };
  try {
    const browser = await chromium.launch({ ...options,
      // Deny hostname resolution as well as URL requests (no DNS traffic).
      args: [...(options.args || []), '--host-resolver-rules=MAP * ~NOTFOUND'],
      proxy: {server: `http://127.0.0.1:${deny.address().port}`, bypass: '<-loopback>'},
    });
    const close = browser.close.bind(browser);
    browser.close = async () => { try { await close(); } finally { await stop(); } };
    return browser;
  } catch (error) { await stop(); throw error; }
};
