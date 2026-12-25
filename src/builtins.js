globalThis.isNaN = function (value) { return Number.isNaN(Number(value)); };
globalThis.isFinite = function (value) { return Number.isFinite(Number(value)); };

const fireTimer = (fn, args) => { fn(...args); };
const fireFinalizer = (fn, value) => { fn(value); };

const getIterator = (() => {
    const wrap = __wrapIterator;
    return source => {
        if (source === null || source === undefined) throw new TypeError("value is not iterable");
        const method = source[Symbol.iterator];
        if (typeof method !== "function") throw new TypeError("value is not iterable");
        const iterator = method.call(source);
        if (iterator === null || (typeof iterator !== "object" && typeof iterator !== "function")) {
            throw new TypeError("iterator must be an object");
        }
        const next = iterator.next;
        if (typeof next !== "function") throw new TypeError("iterator.next is not a function");
        return wrap(iterator, next);
    };
})();

const stepIterator = (iterator, next) => {
    const result = next.call(iterator);
    if (result === null || (typeof result !== "object" && typeof result !== "function")) {
        throw new TypeError("iterator result must be an object");
    }
    return result.done ? [true, undefined] : [false, result.value];
};

const drainInto = (target, iterator, next) => {
    for (;;) {
        const result = next.call(iterator);
        if (result === null || (typeof result !== "object" && typeof result !== "function")) {
            throw new TypeError("iterator result must be an object");
        }
        if (result.done) return target;
        target.push(result.value);
    }
};

const drainIterator = (iterator, next) => drainInto([], iterator, next);

const fillCollection = (target, source, keyed) => {
    if (keyed) {
        for (const item of source) {
            if (item === null || (typeof item !== "object" && typeof item !== "function")) {
                throw new TypeError("iterator value is not an entry object");
            }
            target.set(item[0], item[1]);
        }
    } else {
        for (const item of source) target.add(item);
    }
    return target;
};

const runExecutor = function (executor, promise, fulfill, reject) {
    function invoke(fn) {
        let done = false;
        function fail(error) {
            if (done) return;
            done = true;
            reject(error);
        }
        function resolve(value) {
            if (done) return;
            done = true;
            if (value === promise) {
                reject(new TypeError("promise cannot resolve to itself"));
                return;
            }
            try {
                if (value !== null && (typeof value === "object" || typeof value === "function")) {
                    const then = value.then;
                    if (typeof then === "function") {
                        Promise.resolve().then(() => invoke(then.bind(value)));
                        return;
                    }
                }
                fulfill(value);
            } catch (error) {
                reject(error);
            }
        }
        try {
            fn(resolve, fail);
        } catch (error) {
            fail(error);
        }
    }
    invoke(executor);
    return promise;
};

const resolvePromise = (value, promise, fulfill, reject) =>
    runExecutor(resolve => resolve(value), promise, fulfill, reject);

const resolveThenable = value => Promise.resolve(value);

(() => {
    const isPromise = __isPromise;
    const followPromise = async function (promise, success, failure) {
        let value;
        try {
            value = await promise;
        } catch (error) {
            if (typeof failure === "function") return failure(error);
            throw error;
        }
        if (typeof success === "function") return success(value);
        return value;
    };
    Promise.resolve = function (value) {
        if (isPromise(value) && value.constructor === Promise) return value;
        return new Promise(resolve => resolve(value));
    };
    Promise.reject = function (error) { return new Promise((resolve, reject) => reject(error)); };
    Promise.all = function (values) {
        return new Promise((resolve, reject) => {
            const results = [];
            let remaining = 1;
            for (const value of values) {
                const index = results.length;
                results.push(undefined);
                remaining++;
                let called = false;
                Promise.resolve(value).then(item => {
                    if (called) return;
                    called = true;
                    results[index] = item;
                    if (--remaining === 0) resolve(results);
                }, reject);
            }
            if (--remaining === 0) resolve(results);
        });
    };
    Promise.allSettled = function (values) {
        return new Promise((resolve, reject) => {
            const results = [];
            let remaining = 1;
            for (const value of values) {
                const index = results.length;
                results.push(undefined);
                remaining++;
                let called = false;
                Promise.resolve(value).then(
                    item => {
                        if (called) return;
                        called = true;
                        results[index] = { status: "fulfilled", value: item };
                        if (--remaining === 0) resolve(results);
                    },
                    reason => {
                        if (called) return;
                        called = true;
                        results[index] = { status: "rejected", reason };
                        if (--remaining === 0) resolve(results);
                    }
                );
            }
            if (--remaining === 0) resolve(results);
        });
    };
    Promise.race = function (values) {
        return new Promise((resolve, reject) => {
            for (const value of values) {
                Promise.resolve(value).then(resolve, reject);
            }
        });
    };
    Promise.any = function (values) {
        return new Promise((resolve, reject) => {
            const errors = [];
            let remaining = 1;
            for (const value of values) {
                const index = errors.length;
                errors.push(undefined);
                remaining++;
                let called = false;
                Promise.resolve(value).then(
                    resolve,
                    reason => {
                        if (called) return;
                        called = true;
                        errors[index] = reason;
                        if (--remaining === 0) reject(new AggregateError(errors, "All promises were rejected"));
                    }
                );
            }
            if (--remaining === 0) reject(new AggregateError(errors, "All promises were rejected"));
        });
    };
    Promise.withResolvers = function () {
        let resolve, reject;
        const promise = new Promise((res, rej) => {
            resolve = res;
            reject = rej;
        });
        return { promise, resolve, reject };
    };
    Promise.prototype = Object.freeze({
        then(success, failure) {
            if (!isPromise(this)) throw new TypeError("expected a Promise");
            return followPromise(this, success, failure);
        },
        catch(failure) {
            return this.then(undefined, failure);
        },
        finally(onFinally) {
            if (this === null || (typeof this !== "object" && typeof this !== "function")) {
                throw new TypeError("expected an object");
            }
            if (typeof onFinally !== "function") return this.then(onFinally, onFinally);
            return this.then(
                value => Promise.resolve(onFinally()).then(() => value),
                reason => Promise.resolve(onFinally()).then(() => { throw reason; })
            );
        }
    });
    Object.freeze(Promise);
})();

String.raw = function (template, ...values) {
    const raw = template.raw;
    let text = "";
    for (let i = 0; i < raw.length; i++) {
        if (i && i <= values.length) text += values[i - 1];
        text += raw[i];
    }
    return text;
};

const applyReplacements = function (parts, replace) {
    let text = parts[0];
    for (let i = 1; i < parts.length; i += 2) {
        text += String(replace(...parts[i])) + parts[i + 1];
    }
    return text;
};

const applyGetter = (get, receiver) => get === undefined ? get : get.bind(receiver)();
const applySetter = (set, receiver, value) => {
    set.bind(receiver)(value);
    return value;
};
const stringifyJson = function (root, replacer, gap) {
    const replace = typeof replacer === "function" ? replacer : undefined;
    let names;
    if (Array.isArray(replacer)) {
        const unique = new Set();
        for (const name of replacer) {
            if (typeof name === "string" || typeof name === "number") unique.add(String(name));
        }
        names = [...unique];
    }
    const parents = [];
    function write(holder, key, indent) {
        let value = holder[key];
        if (value !== null && (typeof value === "object" || typeof value === "function")) {
            const toJSON = value.toJSON;
            if (typeof toJSON === "function") value = toJSON.bind(value)(key);
        }
        if (replace) value = replace.bind(holder)(key, value);
        if (typeof value === "function" || typeof value === "symbol") return;
        if (value === null || typeof value !== "object") return JSON.stringify(value);
        if (parents.includes(value)) throw new Error("cannot convert a circular object to JSON");
        if (parents.length > 64) throw new Error("JSON is nested too deeply");
        parents.push(value);
        const inner = gap && indent + gap;
        const parts = [];
        const list = Array.isArray(value);
        if (list) {
            const end = value.length;
            for (let i = 0; i < end; i++) parts.push(write(value, String(i), inner) ?? "null");
        } else {
            for (const name of names ?? Object.keys(value)) {
                const text = write(value, name, inner);
                if (text !== undefined) parts.push(JSON.stringify(name) + (gap ? ": " : ":") + text);
            }
        }
        parents.pop();
        const body = parts.length ? inner + parts.join("," + inner) + (gap && indent) : "";
        return list ? "[" + body + "]" : "{" + body + "}";
    }
    return write({ "": root }, "", "\n");
};
const parseJson = function (root, revive) {
    function visit(holder, key, depth) {
        const value = holder[key];
        if (value !== null && typeof value === "object") {
            if (depth > 64) throw new Error("JSON is nested too deeply");
            const names = Array.isArray(value) ? Array.from(value, (_, i) => String(i)) : Object.keys(value);
            for (const name of names) {
                const item = visit(value, name, depth + 1);
                if (item === undefined) JSON.removeField(value, name);
                else value[name] = item;
            }
        }
        return revive.bind(holder)(key, value);
    }
    return visit({ "": root }, "", 0);
};
const typeofGlobal = name => typeof globalThis[name];

Array.prototype = Object.freeze({
    slice(start = 0, end = this.length) {
        const length = this.length;
        start = Math.trunc(start) || 0;
        end = Math.trunc(end) || 0;
        const first = start < 0 ? Math.max(length + start, 0) : Math.min(length, start);
        const last = end < 0 ? Math.max(length + end, 0) : Math.min(length, end);
        const out = [];
        for (let i = first; i < last; i++) {
            if (i in this) out[i - first] = this[i];
        }
        out.length = Math.max(0, last - first);
        return out;
    },
    findIndex(fn) {
        const end = this.length;
        for (let i = 0; i < end; i++) if (fn(this[i], i, this)) return i;
        return -1;
    },
    map(fn) {
        const out = [];
        const end = this.length;
        for (let i=0; i<end; i++) out[i] = fn(this[i], i, this);
        return out;
    },
    filter(fn) {
        const out = [];
        const end = this.length;
        for (let i=0; i<end; i++) {
            const value = this[i];
            if (fn(value,i,this)) out.push(value);
        }
        return out;
    },
    reduce(fn, ...seed) {
        if (!seed.length && !this.length) throw new TypeError("empty reduction");
        let value = seed.length ? seed[0] : this[0];
        const end = this.length;
        for (let i=seed.length ? 0 : 1; i<end; i++) value=fn(value,this[i],i,this);
        return value;
    },
    forEach(fn) {
        const end = this.length;
        for (let i=0; i<end; i++) fn(this[i],i,this);
    },
    find(fn) {
        const end = this.length;
        for (let i=0; i<end; i++) {
            const value = this[i];
            if (fn(value,i,this)) return value;
        }
    },
    findLast(fn) {
        for (let i=this.length-1; i>=0; i--) {
            const value = this[i];
            if (fn(value,i,this)) return value;
        }
    },
    flatMap(fn) {
        return this.map(fn).flat();
    },
    at(index) {
        index = Math.trunc(index) || 0;
        return this[index < 0 ? this.length + index : index];
    },
    some(fn) {
        const end = this.length;
        for (let i=0; i<end; i++) if (fn(this[i],i,this)) return true;
        return false;
    },
    every(fn) {
        const end = this.length;
        for (let i=0; i<end; i++) if (!fn(this[i],i,this)) return false;
        return true;
    },
    includes(value, from=0) {
        if (from<0) from+=this.length;
        for (let i=from<0 ? 0 : from; i<this.length; i++) {
            if (value===this[i] || (value!==value && this[i]!==this[i])) return true;
        }
        return false;
    },
    join(separator=",") {
        let result="";
        for(let i=0; i<this.length; i++) {
            if (i) result+=separator;
            result+=this[i] ?? "";
        }
        return result;
    }
});
const arrayFrom = Array.from = function (source, fn, receiver) {
    if (source === null || source === undefined) throw new TypeError("cannot convert undefined or null to object");
    const visit = fn === undefined ? fn : fn.bind(receiver);
    const out = [];
    if (typeof source[Symbol.iterator] === "function") {
        let i = 0;
        for (const item of source) out.push(visit === undefined ? item : visit(item, i++));
        return out;
    }
    const end = source.length > 0 ? Math.trunc(source.length) : 0;
    for (let i = 0; i < end; i++) out.push(visit === undefined ? source[i] : visit(source[i], i));
    return out;
};
Uint8Array.from = Uint16Array.from = Uint32Array.from = Int32Array.from = function (source, fn, receiver) {
    const visit = fn === undefined ? fn : fn.bind(receiver);
    if (typeof source === "string") source = [...source];
    else if (source != null && typeof source[Symbol.iterator] === "function") source = [...source];
    else if (source.length === undefined) source = source.size === undefined ? [] : [...source];
    else if (visit || !Array.isArray(source) && source.buffer === undefined) source = arrayFrom(source);
    if (visit) for (let i = 0; i < source.length; i++) source[i] = visit(source[i], i);
    return new this(source);
};
const readDescriptor = function (descriptor) {
    const fields = {};
    for (const name of ["enumerable", "configurable", "value", "writable", "get", "set"]) {
        const value = descriptor[name];
        if (value !== undefined || name in descriptor) fields[name] = value;
    }
    return fields;
};
Object.defineProperty = function (target, key, descriptor) {
    return defineField(target, key, readDescriptor(descriptor));
};
Object.assign = function (target, ...sources) {
    if (target === null || typeof target !== "object" && typeof target !== "function") {
        throw new Error("expected object");
    }
    for (let source of sources) {
        if (typeof source === "string") {
            const chars = [...source];
            if (chars.length !== source.length) throw new Error("unpaired surrogate");
            source = chars;
        }
        if (source === null || typeof source !== "object" && typeof source !== "function") continue;
        for (const key of Object.keys(source)) target[key] = source[key];
    }
    return target;
};
Object.create = function (proto, fields) {
    if (proto !== null) throw new Error("only a null prototype is supported");
    const obj = {};
    if (fields !== undefined) {
        if (fields === null || typeof fields === "string" && fields.length) {
            throw new Error("expected object");
        }
        if (typeof fields === "object" || typeof fields === "function") {
            for (const key of Object.keys(fields)) Object.defineProperty(obj, key, fields[key]);
        }
    }
    return obj;
};
Object.entries = function (source) {
    return Object.keys(source).map(key => [key, source[key]]);
};
Object.values = function (source) {
    return Object.keys(source).map(key => source[key]);
};
Object.fromEntries = function (entries) {
    const obj = {};
    for (const pair of entries) {
        if (pair === null || typeof pair !== "object" && typeof pair !== "function") {
            throw new Error("expected entry object");
        }
        obj[pair[0]] = pair[1];
    }
    return obj;
};

Map.prototype.forEach = function (fn, receiver) {
    const visit = fn.bind(receiver);
    for (let entry = nextEntry(this, 0); entry; entry = nextEntry(this, entry[2])) visit(entry[1], entry[0], this);
};
Set.prototype.forEach = Map.prototype.forEach;
Object.freeze(Map.prototype);
Object.freeze(Set.prototype);
