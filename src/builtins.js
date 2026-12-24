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
    sort(compare) {
        const items = Array.sortable(this, compare);
        const length = items.length;
        if (compare === undefined) return Array.replaceItems(this, items);
        const run = 64;
        let source = [];
        let target = [];
        for (let start = 0; start < length; start += run) {
            const end = Math.min(start + run, length);
            const sorted = [];
            for (let i = start; i < end; i++) {
                const item = items[i];
                let low = 0;
                let high = i - start;
                while (low < high) {
                    const middle = (low + high) >> 1;
                    if (compare(item, sorted[middle]) < 0) high = middle;
                    else low = middle + 1;
                }
                Array.insertItem(sorted, low, item);
            }
            source.push(...sorted);
        }
        for (let width = run; width < length; width *= 2) {
            for (let start = 0; start < length; start += 2 * width) {
                const middle = Math.min(start + width, length);
                const end = Math.min(middle + width, length);
                let left = start;
                let right = middle;
                for (let i = start; i < end; i++) {
                    const takeRight = right < end && (left >= middle || compare(source[right], source[left]) < 0);
                    target[i] = takeRight ? source[right++] : source[left++];
                }
            }
            const temp = source;
            source = target;
            target = temp;
        }
        return Array.replaceItems(this, source);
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
Array.from = function (source, fn) {
    const out=[];
    if (source.length === undefined) source = [...source];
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

Map.prototype.forEach = function (fn, receiver) {
    const visit = fn.bind(receiver);
    for (let entry = Map.nextEntry(this, 0); entry; entry = Map.nextEntry(this, entry[2])) visit(entry[1], entry[0], this);
};
Set.prototype.forEach = Map.prototype.forEach;
Object.freeze(Map.prototype);
Object.freeze(Set.prototype);
