import _ from 'lodash';
import {AbstractModule} from './abstract-module';
import Memory from '../helpers/memory';
import WatchProcess from '../helpers/watch-process';

type ArgumentsType = {[key: string]: string | string[]};

export default class Command extends AbstractModule {
  private static instance: Command;
  private memory: Memory = new Memory();
  private declare locale: string;

  constructor() {
    super();

    Command.instance = this;

    this.memory
      .setContext(this)
      .declareVariables(
        'locale',
      );
  }

  public static create(): Command {
    if (Command.instance) {
      return Command.instance;
    }

    Command.instance = new Command();

    return Command.instance;
  }

  public async init(): Promise<any> {
  }

  public async exec(cmd: string): Promise<string> {
    return await core.process.exec(cmd);
  }

  public async execOfBuffer(cmd: string): Promise<Uint8Array> {
    return await core.process.execBytes(cmd);
  }

  public async watch(cmd: string): Promise<WatchProcess> {
    const process = await core.process.spawn('sh', ['-c', cmd], {detached: true});
    return new WatchProcess(process);
  }

  public async getLocale(): Promise<string> {
    if (undefined !== this.locale) {
      return this.locale;
    }

    const locale: string = core.env.get('LC_ALL') || core.env.get('LANG');

    if (locale) {
      this.locale = locale;
      return this.locale;
    }

    const counts: {[locale: string]: number} = {};

    (await this.exec('locale'))
      .split('\n')
      .map((s: string) => s.trim())
      .forEach((line: string) => {
        const [, value]: string[] = line.split('=').map((s: string) => _.trim(s.trim(), '"'));

        if (!value) {
          return;
        }

        if (undefined === counts[value]) {
          counts[value] = 0;
        } else {
          counts[value] += 1;
        }
      });

    const findLocale: {locale: string, c: number} = _.maxBy(
      Object.keys(counts)
        .map((locale: string): any => ({locale, c: counts[locale]})),
      'c',
    );

    if (findLocale) {
      this.locale = findLocale.locale;
    }

    return this.locale;
  }

  public addSlashes(cmd: string): string {
    return cmd.split('\\').join('\\\\').split('"').join('\\"');
  }

  public getArguments(): ArgumentsType {
    const args: string[] = core.os.getArgv().slice();
    args.shift();

    const params: ArgumentsType = {};

    const append = (field: string, value: string): void => {
      const prepareValue: string | string[] = value
        ? value.split(',').map((s: string) => s.trim())
        : undefined;

      params[field] = (undefined === prepareValue) || (prepareValue.length > 1) ? prepareValue : prepareValue[0];
    };

    args.forEach((arg: string) => {
      if ('' === _.trim(arg, '.')) {
        return;
      }

      const line: string = arg.startsWith('-') ? _.trim(arg, '-') : arg;
      const [field, value]: string[] = line.split('=');

      append(field, value);
    });

    return params;
  }
}