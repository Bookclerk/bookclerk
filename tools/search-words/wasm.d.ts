// The Wasm module `npm run build` makes, as the runtime hands it over.
declare module "*.wasm" {
  const module: WebAssembly.Module;
  export default module;
}
