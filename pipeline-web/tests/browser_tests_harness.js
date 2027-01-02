// Runs a rendered client script in Node, with a minimal stand in for a
// browser. Prints every request the script sends back to the server.
//
// Usage: node browser_tests_harness.js <script file>
//
// Output is a single line of JSON with three things: any error the script
// threw, whether its complete handler ran, and the URL and form body of
// each request. The reply to every request is a payload with no JavaScript
// Property in it, which lets the script complete after one round.
'use strict';
const fs = require('fs');
const vm = require('vm');

const script = fs.readFileSync(process.argv[2], 'utf8');

// Session storage, limited to the members the script reads.
function makeStorage() {
    const data = {};
    const methods = {
        getItem: (k) => Object.prototype.hasOwnProperty.call(data, String(k))
            ? data[String(k)] : null,
        setItem: (k, v) => { data[String(k)] = String(v); },
        removeItem: (k) => { delete data[String(k)]; },
        key: (i) => Object.keys(data)[i] === undefined
            ? null : Object.keys(data)[i],
        clear: () => Object.keys(data).forEach((k) => delete data[k])
    };
    return new Proxy(data, {
        get(t, p) {
            if (p === 'length') { return Object.keys(data).length; }
            if (Object.prototype.hasOwnProperty.call(methods, p)) {
                return methods[p];
            }
            return typeof p === 'string' ? data[p] : undefined;
        },
        set(t, p, v) { data[String(p)] = String(v); return true; }
    });
}

// Cookie jar behind document.cookie, like the one a browser keeps.
const jar = {};
const documentStub = {};
Object.defineProperty(documentStub, 'cookie', {
    get: () => Object.keys(jar).map((k) => k + '=' + jar[k]).join('; '),
    set: (v) => {
        const pair = String(v).split(';')[0];
        const at = pair.indexOf('=');
        if (at > 0) { jar[pair.substring(0, at).trim()] = pair.substring(at + 1); }
    }
});

const requests = [];
const answer = '{"javascriptProperties":[]}';

// XMLHttpRequest, limited to the members the script uses.
function XMLHttpRequestStub() {
    this.withCredentials = false;
    this.status = 0;
    this.responseText = '';
    this.headers = {};
}
XMLHttpRequestStub.prototype.open = function (method, url) {
    this.method = method;
    this.url = url;
};
XMLHttpRequestStub.prototype.setRequestHeader = function (name, value) {
    this.headers[name] = value;
};
XMLHttpRequestStub.prototype.send = function (body) {
    requests.push({ url: this.url, body: body === undefined ? null : body });
    const xhr = this;
    setTimeout(() => {
        xhr.status = 200;
        xhr.responseText = answer;
        if (typeof xhr.onload === 'function') { xhr.onload(); }
    }, 0);
};

const fetchStub = (url, init) => {
    requests.push({ url: url, body: init && init.body !== undefined ? init.body : null });
    return Promise.resolve({
        ok: true,
        status: 200,
        text: () => Promise.resolve(answer),
        json: () => Promise.resolve(JSON.parse(answer))
    });
};

const log = [];
const sandbox = {
    console: {
        log: (...a) => log.push(a.join(' ')),
        warn: (...a) => log.push(a.join(' ')),
        error: (...a) => log.push(a.join(' '))
    },
    document: documentStub,
    sessionStorage: makeStorage(),
    localStorage: makeStorage(),
    navigator: { userAgent: 'node' },
    location: { href: 'https://publisher.example.test/', protocol: 'https:' },
    XMLHttpRequest: XMLHttpRequestStub,
    fetch: fetchStub,
    Promise: Promise,
    setTimeout: setTimeout,
    clearTimeout: clearTimeout,
    addEventListener: () => {},
    removeEventListener: () => {}
};
const context = vm.createContext(sandbox);
// As in a browser, the global object is the window.
vm.runInContext('var window = this;', context);

let error = null;
let completed = false;
try {
    vm.runInContext(script, context, { filename: 'rendered.js' });
    vm.runInContext('fod', context).complete(() => { completed = true; });
} catch (err) {
    error = String(err && err.message);
}

setTimeout(() => {
    process.stdout.write(JSON.stringify({
        error: error,
        completed: completed,
        requests: requests,
        log: log
    }) + '\n');
}, 500);
