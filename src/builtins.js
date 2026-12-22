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
    splice(...args) {
        const length = this.length;
        const start = Math.trunc(args[0]) || 0;
        const first = start < 0 ? Math.max(length + start, 0) : Math.min(length, start);
        const count = args.length === 1 ? length - first : Math.min(length - first, Math.max(0, Math.trunc(args[1]) || 0));
        const insert = Math.max(0, args.length - 2);
        const removed = [];
        for (let i = 0; i < count; i++) removed.push(this[first + i]);
        if (insert > count) {
            for (let i = length - 1; i >= first + count; i--) this[i + insert - count] = this[i];
        } else if (insert < count) {
            for (let i = first + count; i < length; i++) this[i + insert - count] = this[i];
        }
        for (let i = 0; i < insert; i++) this[first + i] = args[i + 2];
        this.length = length + insert - count;
        return removed;
    },
    sort(compare) {
        if (compare !== undefined && typeof compare !== "function") throw "expected a comparator";
        const length = this.length;
        if (length < 2) return this;
        let source = [];
        let target = [];
        for (let i = 0; i < length; i++) source.push(this[i]);
        for (let width = 1; width < length; width *= 2) {
            for (let start = 0; start < length; start += 2 * width) {
                const middle = Math.min(start + width, length);
                const end = Math.min(middle + width, length);
                let left = start;
                let right = middle;
                for (let i = start; i < end; i++) {
                    const a = source[left];
                    const b = source[right];
                    const takeRight = right < end && (left >= middle || (b !== undefined &&
                        (a === undefined || (compare ? compare(a, b) > 0 : String(a) > String(b)))));
                    target[i] = takeRight ? source[right++] : source[left++];
                }
            }
            const temp = source;
            source = target;
            target = temp;
        }
        for (let i = 0; i < length; i++) this[i] = source[i];
        return this;
    },
    findIndex(fn) {
        const end = this.length;
        for (let i = 0; i < end; i++) if (fn(this[i], i, this)) return i;
        return -1;
    },
    pop() {
        if (!this.length) return undefined;
        const value = this[this.length - 1];
        this.length -= 1;
        return value;
    },
    push(...values) {
        for (const value of values) this[this.length] = value;
        return this.length;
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
Array.from = function (source, fn) {
    const out=[];
    const end=source.length;
    for(let i=0; i<end; i++) out[i]=fn === undefined ? source[i] : fn(source[i],i);
    return out;
};
Object.entries = function (source) {
    return Object.keys(source).map(key => [key, source[key]]);
};
Object.values = function (source) {
    return Object.keys(source).map(key => source[key]);
};
Object.fromEntries = function (entries) {
    const obj={};
    for(const pair of entries) obj[pair[0]]=pair[1];
    return obj;
};

const collectionIterators = new WeakMap();
function Map(entries) {
    let head = null;
    let tail = null;
    let index = {};
    function primitive(key) {
        return key === null || (typeof key !== "object" && typeof key !== "function");
    }
    function find(key) {
        if (primitive(key)) return index[typeof key + ":" + key];
        let node = head;
        while (node) {
            if (node.key === key) return node;
            node = node.next;
        }
    }
    const map = {
        size: 0,
        has(key) { return !!find(key); },
        get(key) { return find(key)?.value; },
        set(key, value) {
            const old = find(key);
            if (old) old.value = value;
            else {
                const node = { key, value, prev: tail, next: null };
                if (primitive(key)) index[typeof key + ":" + key] = node;
                if (tail) tail.next = node;
                else head = node;
                tail = node;
                this.size += 1;
            }
            return this;
        },
        delete(key) {
            const target = find(key);
            if (!target) return false;
            if (primitive(key)) index[typeof key + ":" + key] = undefined;
            if (target.prev) target.prev.next = target.next;
            else head = target.next;
            if (target.next) target.next.prev = target.prev;
            else tail = target.prev;
            this.size -= 1;
            return true;
        },
        entries() {
            const items = [];
            for (let node = head; node; node = node.next) items.push([node.key, node.value]);
            return items;
        },
        keys() { return this.entries().map(pair => pair[0]); },
        values() { return this.entries().map(pair => pair[1]); },
        forEach(fn, receiver) {
            const visit = fn.bind(receiver);
            for (let node = head; node; node = node.next) visit(node.value, node.key, this);
        },
        clear() {
            head = null;
            tail = null;
            index = {};
            this.size = 0;
        }
    };
    if (entries != null) {
        for (const pair of entries) map.set(pair[0], pair[1]);
    }
    collectionIterators.set(map, map.entries);
    return map;
}

function Set(values) {
    const map = new Map();
    const set = {
        size: 0,
        has(key) { return map.has(key); },
        keys() { return map.keys(); },
        values() { return map.keys(); },
        entries() { return map.keys().map(key => [key, key]); },
        forEach(fn, receiver) {
            const visit = fn.bind(receiver);
            map.forEach((value, key) => visit(key, key, this));
        },
        add(key) {
            map.set(key, true);
            this.size = map.size;
            return this;
        },
        delete(key) {
            const removed = map.delete(key);
            this.size = map.size;
            return removed;
        },
        clear() {
            map.clear();
            this.size = 0;
        }
    };
    if (values != null) {
        for (const value of values) set.add(value);
    }
    collectionIterators.set(set, set.values);
    return set;
}
