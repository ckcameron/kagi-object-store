// SPDX-License-Identifier: CC-BY-NC-SA-4.0
// Keep browser requests bounded and strictly same-origin. A timeout is not
// evidence that an interrupted mutation failed; do not automatically retry it.
const KagiConsoleTransport = (() => {
  async function request(path, options = {}, read = r => r.json()) {
    if (typeof path !== 'string' || !path.startsWith('/') || path.startsWith('//') || /[\\\x00-\x1f\x7f]/.test(path))
      throw new Error('Console requests must use a same-origin path.');
    const {timeoutMs, ...settings} = options || {};
    const method = String(settings.method || 'GET').toUpperCase();
    const mutation = !['GET','HEAD'].includes(method);
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs ?? (mutation ? 60000 : 10000));
    try {
      const response = await fetch(path, {...settings, credentials:'same-origin',
        redirect:'error', cache:'no-store', signal:controller.signal});
      if (!response.ok) {
        const detail = (await response.text()).slice(0,2000);
        if (response.status === 401)
          throw new Error('HTTP 401: console authentication required. Reopen /ui and sign in.');
        throw new Error('HTTP ' + response.status + (detail ? ': ' + detail : ''));
      }
      return await read(response);
    } catch (error) {
      if (controller.signal.aborted)
        throw new Error('Request timed out. ' + (mutation ?
          'The operation may have completed; refresh its state before retrying.' :
          'Check the node connection and retry.'));
      throw error;
    } finally {
      clearTimeout(timer);
    }
  }
  function singleFlight(work) {
    let pending;
    return (...args) => {
      if (!pending) pending = Promise.resolve().then(() => work(...args)).finally(() => {pending = undefined;});
      return pending;
    };
  }
  return {request,singleFlight};
})();
if (typeof module !== 'undefined' && module.exports) module.exports = KagiConsoleTransport;
