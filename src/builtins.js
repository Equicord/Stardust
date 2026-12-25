globalThis.isNaN = function (value) { return Number.isNaN(Number(value)); };
globalThis.isFinite = function (value) { return Number.isFinite(Number(value)); };

const fireTimer = (fn, args) => { fn(...args); };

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
                reject("promise cannot resolve to itself");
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

Promise.resolve = function (value) { return new Promise(resolve => resolve(value)); };
Promise.reject = function (error) { return new Promise((resolve, reject) => reject(error)); };
Promise.all = function (values) {
    return new Promise((resolve, reject) => {
        const results = [];
        let remaining = 1;
        for (const value of values) {
            const index = results.length;
            results.push(undefined);
            remaining++;
            Promise.resolve(value).then(item => {
                results[index] = item;
                if (--remaining === 0) resolve(results);
            }, reject);
        }
        if (--remaining === 0) resolve(results);
    });
};
Promise.prototype = Object.freeze({
    async then(success, failure) {
        let value;
        try {
            value = await this;
        } catch (error) {
            if (typeof failure === "function") return failure(error);
            throw error;
        }
        if (typeof success === "function") return success(value);
        return value;
    },
    async catch(failure) {
        try {
            return await this;
        } catch (error) {
            if (typeof failure === "function") return failure(error);
            throw error;
        }
    }
});
Object.freeze(Promise);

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
        if (typeof value === "function") return;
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

function Error(message) {
    return { name: "Error", message: message === undefined ? "" : "" + message };
}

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
        if (!seed.length && !this.length) throw new Error("empty reduction");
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
const arrayFrom = Array.from = function (source, fn) {
    const out=[];
    if (source.length === undefined) source = [...source];
    const end=source.length;
    for(let i=0; i<end; i++) out[i]=fn === undefined ? source[i] : fn(source[i],i);
    return out;
};
Uint8Array.from = Uint16Array.from = Uint32Array.from = Int32Array.from = function (source, fn, receiver) {
    const visit = fn === undefined ? fn : fn.bind(receiver);
    if (typeof source === "string") source = [...source];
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
