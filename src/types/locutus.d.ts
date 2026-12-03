declare module 'locutus/php/array/array_filter' {
  const array_filter: (array: {[key: string]: unknown} | unknown[], callback: Function) => unknown[];
  export default array_filter;
}

declare module 'locutus/php/info/version_compare' {
  const version_compare: (version1: string, version2: string, operator?: string) => boolean | number;
  export default version_compare;
}
