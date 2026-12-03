/**
 * Бинарный VDF Steam без Node Buffer: Uint8Array + DataView.
 * Формат: type byte (0 map, 1 string, 2 uint32, 8 map end), имя с NUL, значение.
 */

export type VdfValue = string | number | {[key: string]: VdfValue};
export type VdfMap = {[key: string]: VdfValue};

const MAP = 0;
const STRING = 1;
const NUMBER = 2;
const MAP_END = 8;

export function readVdf(bytes: Uint8Array, offset: number = 0): VdfMap {
  const decoder: TextDecoder = new TextDecoder('utf-8');
  let position: number = offset;

  const byte = (): number => {
    const value: number = bytes[position];
    position++;
    return value;
  };

  const uint32 = (): number => {
    const value: number = new DataView(bytes.buffer, bytes.byteOffset + position, 4).getUint32(0, true);
    position += 4;
    return value;
  };

  const string = (): string => {
    const start: number = position;
    while (position < bytes.length && 0 !== bytes[position]) {
      position++;
    }

    const value: string = decoder.decode(bytes.subarray(start, position));
    position++;
    return value;
  };

  const map = (): VdfMap => {
    const contents: VdfMap = {};

    for (;;) {
      const type: number = byte();

      if (MAP_END === type) {
        return contents;
      }

      const name: string = string();

      if (MAP === type) {
        contents[name] = map();
      } else if (STRING === type) {
        contents[name] = string();
      } else if (NUMBER === type) {
        contents[name] = uint32();
      } else {
        throw new Error(`Unknown VDF type ${type} at ${name}`);
      }
    }
  };

  return map();
}

export function writeVdf(map: VdfMap): Uint8Array {
  const encoder: TextEncoder = new TextEncoder();
  const chunks: Uint8Array[] = [];

  const byte = (value: number): void => {
    chunks.push(Uint8Array.of(value));
  };

  const uint32 = (value: number): void => {
    const buffer: Uint8Array = new Uint8Array(4);
    new DataView(buffer.buffer).setUint32(0, value >>> 0, true);
    chunks.push(buffer);
  };

  const string = (value: string): void => {
    if (value.includes('\0')) {
      throw new Error('Strings in VDF files cannot have null chars ("\\0")');
    }

    chunks.push(encoder.encode(value));
    byte(0);
  };

  const addMap = (contents: VdfMap): void => {
    for (const key of Object.keys(contents)) {
      const value: VdfValue = contents[key];

      if ('number' === typeof value) {
        byte(NUMBER);
        string(key);
        uint32(value);
      } else if ('string' === typeof value) {
        byte(STRING);
        string(key);
        string(value);
      } else if ('object' === typeof value && value !== null) {
        byte(MAP);
        string(key);
        addMap(value);
      } else {
        throw new Error(`Type at ${key} (${typeof value}) is not allowed in VDF files`);
      }
    }

    byte(MAP_END);
  };

  addMap(map);

  const total: number = chunks.reduce((sum: number, chunk: Uint8Array): number => sum + chunk.length, 0);
  const output: Uint8Array = new Uint8Array(total);
  let offset: number = 0;

  for (const chunk of chunks) {
    output.set(chunk, offset);
    offset += chunk.length;
  }

  return output;
}
