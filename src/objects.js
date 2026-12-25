const isObject = value => value !== null && (typeof value === "object" || typeof value === "function");
const toLen = value => Math.max(0, Math.trunc(Number(value)) || 0);
const toIndex = (value, len) => {
    const index = Math.trunc(Number(value)) || 0;
    return index < 0 ? Math.max(len + index, 0) : Math.min(index, len);
};

const proxyTrap = (handler, name) => {
    const trap = handler[name];
    if (trap === undefined || trap === null) return;
    if (typeof trap !== "function") refuse("proxy trap " + name + " is not a function");
    return trap.bind(handler);
};

const proxyGet = (target, key, receiver) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "get");
        if (trap) return trap(parts[0], key, receiver);
        target = parts[0];
    }
    const accessor = accessorOf(target, key);
    return accessor ? applyGetter(accessor[0], receiver) : target[key];
};

const proxySet = (target, key, value, receiver) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "set");
        if (trap) return !!trap(parts[0], key, value, receiver);
        target = parts[0];
    }
    return setKey(target, key, value, receiver);
};
const applySet = (target, key, value) => {
    if (!proxySet(target, key, value, target)) refuse("cannot assign to " + key);
    return value;
};

const proxyHas = (target, key) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "has");
        if (trap) return !!trap(parts[0], key);
        target = parts[0];
    }
    return key in target;
};

const deleteKey = (target, key) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "deleteProperty");
        if (trap) return !!trap(parts[0], key);
        target = parts[0];
    }
    return removeField(target, key);
};
const applyDelete = (target, key) => deleteKey(target, key) || refuse("cannot delete " + key);

const proxyOwnKeys = target => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "ownKeys");
        if (trap) {
            const raw = trap(parts[0]);
            if (!isObject(raw)) refuse("ownKeys trap must return an object");
            const len = toLen(raw.length);
            const out = [];
            const seen = new Set();
            for (let i = 0; i < len; i++) {
                const key = raw[i];
                if (typeof key !== "string") refuse("ownKeys trap returned a non-string key");
                if (seen.has(key)) refuse("ownKeys trap returned duplicate key " + key);
                seen.add(key);
                out.push(key);
            }
            return out;
        }
        target = parts[0];
    }
    return fieldNames(target);
};

const completeDescriptor = raw => {
    const hasGet = "get" in raw;
    const hasSet = "set" in raw;
    const hasData = "value" in raw || "writable" in raw;
    if ((hasGet || hasSet) && hasData) refuse("a property cannot have both accessors and a value");
    if (hasGet && raw.get !== undefined && typeof raw.get !== "function") refuse("get must be a function");
    if (hasSet && raw.set !== undefined && typeof raw.set !== "function") refuse("set must be a function");
    if (hasGet || hasSet) {
        return {
            get: raw.get,
            set: raw.set,
            enumerable: !!raw.enumerable,
            configurable: !!raw.configurable,
        };
    }
    return {
        value: raw.value,
        writable: !!raw.writable,
        enumerable: !!raw.enumerable,
        configurable: !!raw.configurable,
    };
};

const proxyDescribe = (target, key) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "getOwnPropertyDescriptor");
        if (trap) {
            const desc = trap(parts[0], key);
            if (desc === undefined) {
                const real = proxyDescribe(parts[0], key);
                if (real && !real.configurable) refuse("cannot report non-configurable property " + key + " as non-existent");
                return undefined;
            }
            if (!isObject(desc)) refuse("getOwnPropertyDescriptor trap must return an object or undefined");
            const result = completeDescriptor(readDescriptor(desc));
            if (!result.configurable) {
                const real = proxyDescribe(parts[0], key);
                if (!real || real.configurable) refuse("cannot report property " + key + " as non-configurable");
            }
            return result;
        }
        target = parts[0];
    }
    return describeField(target, key);
};

const proxyKeys = target => {
    const keys = proxyOwnKeys(target);
    const out = [];
    for (let i = 0; i < keys.length; i++) {
        const key = keys[i];
        const desc = proxyDescribe(target, key);
        if (desc && desc.enumerable) out.push(key);
    }
    return out;
};

const proxyValues = source => {
    const kind = proxyIterable(source);
    if (!kind) refuse("value is not iterable");
    if (kind === "map") return proxyTargetValues(source);
    const out = [];
    for (let i = 0; ; i++) {
        const len = toLen(source.length);
        if (i >= len) break;
        out.push(source[i]);
    }
    return out;
};

const proxyApply = (target, receiver, args) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "apply");
        if (trap) return trap(parts[0], receiver, args);
        target = parts[0];
    }
    return target.bind(receiver)(...args);
};

const proxyPlain = (value, key, seen) => {
    if (isObject(value)) {
        const toJson = value.toJSON;
        if (typeof toJson === "function") value = toJson.bind(value)(key);
    }
    if (!isObject(value)) return value;
    if (typeof value === "function") return undefined;
    if (seen.has(value)) refuse("circular structure");
    seen.add(value);
    try {
        if (Array.isArray(value)) {
            const out = [];
            const len = toLen(value.length);
            for (let i = 0; i < len; i++) {
                const item = proxyPlain(value[i], String(i), seen);
                out.push(item === undefined ? null : item);
            }
            return out;
        }
        const out = {};
        for (const name of Object.keys(value)) {
            const item = proxyPlain(value[name], name, seen);
            if (item !== undefined) out[name] = item;
        }
        return out;
    } finally {
        seen.delete(value);
    }
};
const proxyStringify = value => stringifyPlain(proxyPlain(value, "", new Set()));

const proxyTyped = (ctor, source) => new ctor(arrayFrom(source));
const proxyMap = source => {
    const map = new Map();
    for (const pair of source) map.set(pair[0], pair[1]);
    return map;
};
const proxySetCollection = source => {
    const set = new Set();
    for (const item of source) set.add(item);
    return set;
};

const arrayFallbacks = {
    push(...items) {
        let len = toLen(this.length);
        for (let i = 0; i < items.length; i++) this[len++] = items[i];
        this.length = len;
        return len;
    },
    pop() {
        const len = toLen(this.length);
        if (!len) {
            this.length = 0;
            return undefined;
        }
        const last = len - 1;
        const value = this[last];
        delete this[last];
        this.length = last;
        return value;
    },
    shift() {
        const len = toLen(this.length);
        if (!len) {
            this.length = 0;
            return undefined;
        }
        const first = this[0];
        for (let i = 1; i < len; i++) {
            if (i in this) this[i - 1] = this[i];
            else delete this[i - 1];
        }
        delete this[len - 1];
        this.length = len - 1;
        return first;
    },
    unshift(...items) {
        const len = toLen(this.length);
        const add = items.length;
        if (add) {
            for (let i = len; i > 0; i--) {
                const from = i - 1;
                const to = from + add;
                if (from in this) this[to] = this[from];
                else delete this[to];
            }
            for (let i = 0; i < add; i++) this[i] = items[i];
        }
        this.length = len + add;
        return len + add;
    },
    splice(...args) {
        const len = toLen(this.length);
        const first = args.length ? toIndex(args[0], len) : 0;
        const remove = args.length === 0 ? 0 : args.length === 1 ? len - first
            : Math.min(Math.max(Math.trunc(Number(args[1])) || 0, 0), len - first);
        const items = args.slice(2);
        const add = items.length;
        const out = [];
        for (let i = 0; i < remove; i++) {
            if (first + i in this) out[i] = this[first + i];
        }
        out.length = remove;
        if (add < remove) {
            for (let i = first; i < len - remove; i++) {
                const from = i + remove;
                const to = i + add;
                if (from in this) this[to] = this[from];
                else delete this[to];
            }
            for (let i = len; i > len - remove + add; i--) delete this[i - 1];
        } else if (add > remove) {
            for (let i = len - remove; i > first; i--) {
                const from = i + remove - 1;
                const to = i + add - 1;
                if (from in this) this[to] = this[from];
                else delete this[to];
            }
        }
        for (let i = 0; i < add; i++) this[first + i] = items[i];
        this.length = len - remove + add;
        return out;
    },
    reverse() {
        const len = toLen(this.length);
        const mid = Math.floor(len / 2);
        for (let lower = 0; lower < mid; lower++) {
            const upper = len - lower - 1;
            const hasLower = lower in this;
            const lowerVal = hasLower ? this[lower] : undefined;
            const hasUpper = upper in this;
            const upperVal = hasUpper ? this[upper] : undefined;
            if (hasLower && hasUpper) {
                this[lower] = upperVal;
                this[upper] = lowerVal;
            } else if (!hasLower && hasUpper) {
                this[lower] = upperVal;
                delete this[upper];
            } else if (hasLower && !hasUpper) {
                delete this[lower];
                this[upper] = lowerVal;
            }
        }
        return this;
    },
    concat(...args) {
        const out = [];
        let at = 0;
        const all = [this, ...args];
        for (let j = 0; j < all.length; j++) {
            const item = all[j];
            if (Array.isArray(item)) {
                const len = toLen(item.length);
                for (let i = 0; i < len; i++) {
                    if (i in item) out[at] = item[i];
                    at++;
                }
            } else {
                out[at++] = item;
            }
        }
        out.length = at;
        return out;
    },
    indexOf(wanted, from = 0) {
        const len = toLen(this.length);
        if (!len) return -1;
        let i = Math.trunc(Number(from)) || 0;
        if (i < 0) i = Math.max(len + i, 0);
        for (; i < len; i++) if (i in this && this[i] === wanted) return i;
        return -1;
    },
    lastIndexOf(wanted, ...rest) {
        const len = toLen(this.length);
        if (!len) return -1;
        let i = rest.length ? Math.trunc(Number(rest[0])) || 0 : len - 1;
        if (i >= 0) i = Math.min(i, len - 1);
        else i = len + i;
        for (; i >= 0; i--) if (i in this && this[i] === wanted) return i;
        return -1;
    },
    flat(depth = 1) {
        const max = Math.trunc(Number(depth)) || 0;
        const out = [];
        const visit = (source, level) => {
            const len = toLen(source.length);
            for (let i = 0; i < len; i++) {
                if (!(i in source)) continue;
                const item = source[i];
                if (level > 0 && Array.isArray(item)) visit(item, level - 1);
                else out.push(item);
            }
        };
        visit(this, max);
        return out;
    },
    sort(compare) {
        if (compare !== undefined && typeof compare !== "function") refuse("expected a comparator");
        const len = toLen(this.length);
        const items = [];
        let defined = 0;
        for (let i = 0; i < len; i++) {
            if (!(i in this)) continue;
            const item = this[i];
            defined++;
            if (item !== undefined) items.push(item);
        }
        if (items.length > 1) items.sort(compare);
        for (let i = 0; i < items.length; i++) this[i] = items[i];
        for (let i = items.length; i < defined; i++) this[i] = undefined;
        for (let i = defined; i < len; i++) delete this[i];
        return this;
    },
};

const copyProperties = (source, known = []) => {
    const copy = {};
    for (const key of proxyOwnKeys(source)) {
        if (known.includes(key)) continue;
        const desc = proxyDescribe(source, key);
        if (desc && desc.enumerable) copy[key] = source[key];
    }
    return copy;
};

const defineKey = (target, key, fields) => !!defineField(target, key, fields, true);
const setKey = (target, key, value, receiver) => {
    const accessor = accessorOf(target, key);
    if (accessor) {
        if (accessor[1]) applySetter(accessor[1], receiver, value);
        return !!accessor[1];
    }
    if (!canWrite(target, key)) return false;
    if (receiver === target || unwrapProxy(receiver) === target) {
        target[key] = value;
        return true;
    }
    const own = proxyDescribe(receiver, key);
    if (own) return !!own.writable && defineKey(receiver, key, { value });
    return defineKey(receiver, key, { value, writable: true, enumerable: true, configurable: true });
};

Object.hasOwn = (target, key) => proxyParts(target)
    ? proxyDescribe(target, String(key)) !== undefined
    : hasOwnField(target, key);
Object.defineProperties = function (target, properties) {
    const list = Object.keys(properties).map(key => [key, readDescriptor(properties[key])]);
    for (const [key, fields] of list) defineField(target, key, fields);
    return target;
};
Object.getOwnPropertyDescriptor = (target, key) => {
    if (!isObject(target)) refuse("expected object");
    return proxyDescribe(target, String(key));
};
Object.getOwnPropertyNames = target => {
    if (!isObject(target)) refuse("expected object");
    return proxyOwnKeys(target);
};
const Reflect = {
    get(target, key, receiver = target) {
        if (!isObject(target)) refuse("expected object");
        return proxyGet(target, String(key), receiver);
    },
    set(target, key, value, receiver = target) {
        if (!isObject(target)) refuse("expected object");
        return proxySet(target, String(key), value, receiver);
    },
    has: (target, key) => key in target,
    deleteProperty(target, key) {
        if (!isObject(target)) refuse("expected object");
        return deleteKey(target, String(key));
    },
    ownKeys(target) {
        if (!isObject(target)) refuse("expected object");
        return proxyOwnKeys(target);
    },
    getOwnPropertyDescriptor(target, key) {
        if (!isObject(target)) refuse("expected object");
        return proxyDescribe(target, String(key));
    },
    defineProperty: (target, key, descriptor) => defineKey(target, key, readDescriptor(descriptor)),
};
