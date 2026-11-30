let converter;
export const simplify = text => (converter ??= require("./opencc.js").Converter({ from: "tw", to: "cn" }))(text);
export const toRomaji = text => require("./wanakana.js").toRomaji(text);
export const romanizeHan = text => require("./pinyin.js").pinyin(text, { toneType: "none", type: "array" }).join("");
