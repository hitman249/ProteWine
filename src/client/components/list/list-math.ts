import Helpers from '../../modules/helpers.ts';

export const DUMMY: symbol = Symbol('dummy item');

export type ListMathParams = {
  itemSize: number,
  itemSpace: number,
  headersDummy: number,
  paddingIndent: number,
  itemCenter: boolean,
};

export type ListPosition = {
  index: number,
  position: number,
  percent: number,
  active: boolean,
};

export type ListSlice = {
  items: unknown[],
  indexTags: number[],
};

/** The percentage of the original `AnimateRange`, without its mutable state. */
function range_percent(start: number, end: number, value: number): number {
  const from: number = start < end ? start : end;
  const to: number = start > end ? start : end;

  if (value === to && value === from) {
    return 100;
  }

  if (value < from || value > to) {
    return 0;
  }

  const delta: number = 0 === from ? 0 : (0 <= from ? -from : Math.abs(from));
  return ((value + delta) / (to + delta)) * 100;
}

/**
 * The same slicing and positioning formulas the Electron client's VirtualList
 * ran in the DOM. GPUI has no `transform`, so the result's absolute `position`
 * is what the sticker writes to `left`/`top` instead.
 */
export default class ListMath {
  private readonly params: ListMathParams;

  constructor(params: ListMathParams) {
    this.params = params;
  }

  private get margin(): number {
    return Math.trunc(this.params.itemSpace);
  }

  private get first(): number {
    return (this.params.headersDummy * this.params.itemSize) + this.params.paddingIndent + this.margin;
  }

  private get startLeftPosition(): number {
    return this.first - this.params.itemSize - this.margin;
  }

  private get endLeftPosition(): number {
    return this.startLeftPosition + this.params.itemSize;
  }

  private get startRightPosition(): number {
    return this.params.itemSize + this.margin + this.first;
  }

  public getNumItems(viewport: number): number {
    return Math.ceil(viewport / this.params.itemSize) + 1
      + Math.ceil(Math.abs(this.params.paddingIndent) / this.params.itemSize)
      + this.params.headersDummy;
  }

  public getStartIndex(scroll: number): number {
    return Math.floor(scroll / this.params.itemSize);
  }

  public getNaturalIndex(indexTag: number, scroll: number, viewport: number): number {
    const numItems: number = this.getNumItems(viewport);
    const startIndex: number = this.getStartIndex(scroll);
    const numOverlap: number = startIndex % numItems;

    if (indexTag < numOverlap) {
      return startIndex + (numItems - numOverlap) + indexTag;
    }

    return startIndex - numOverlap + indexTag;
  }

  private getAppendSpace(indexTag: number, naturalIndex: number, scroll: number, direction: boolean, viewport: number): number {
    const position: number = (naturalIndex * this.params.itemSize) - (this.params.headersDummy * this.params.itemSize);

    if (this.params.itemCenter) {
      if (direction) {
        if (scroll > position) {
          return 0;
        }

        if (scroll > position - this.params.itemSize) {
          return this.params.itemSpace;
        }
      }

      if (!direction && scroll >= position) {
        if (scroll < (position + this.params.itemSize)) {
          return this.params.itemSpace;
        }

        return 0;
      }
    }

    if (direction && scroll > position) {
      return 0;
    }

    if (!direction && scroll < position + this.params.itemSize) {
      return this.params.itemCenter ? this.params.itemSpace * 2 : this.params.itemSpace;
    }

    return indexTag !== this.getNumOverlap(scroll, viewport) ? (this.params.itemCenter ? this.params.itemSpace * 2 : this.params.itemSpace) : 0;
  }

  private getNumOverlap(scroll: number, viewport: number): number {
    const numItems: number = this.getNumItems(viewport);
    return this.getStartIndex(scroll) % numItems;
  }

  private getPercent(active: boolean, position: number, direction: boolean): number {
    if (false === active) {
      return 0;
    }

    const first: number = this.first;

    if (position === first) {
      return 100;
    }

    if (position === this.startLeftPosition) {
      return 0;
    }

    if (direction) {
      if (position <= this.endLeftPosition && position >= this.startLeftPosition) {
        return range_percent(this.startLeftPosition, this.endLeftPosition, position);
      }

      if (position > this.endLeftPosition && position <= this.startRightPosition) {
        return 100 - ((position - first) / this.params.itemSize * 100);
      }
    } else {
      if (this.startLeftPosition <= position && position < first) {
        return range_percent(first - this.params.itemSize, first, position);
      }

      if (position >= first && position <= this.startRightPosition) {
        if (!this.params.itemCenter) {
          return 100 - range_percent(first, first + this.params.itemSize, position);
        }

        return 100 - ((position - (this.startRightPosition - this.params.itemSize)) / this.params.itemSize * 100);
      }
    }

    return 0;
  }

  private getFixPosition(active: boolean, position: number, percent: number, direction: boolean): number {
    if (!active) {
      return position;
    }

    const first: number = this.first;
    const margin: number = this.margin;

    if (!this.params.itemCenter && position >= first) {
      return position;
    }

    if (direction) {
      if (position < first) {
        return position + Math.trunc(margin / 100 * percent);
      }

      if (position >= first) {
        return position + (margin - Math.trunc(margin / 100 * percent));
      }
    } else {
      if (position <= first) {
        return position - Math.trunc(margin / 100 * (100 - percent));
      }

      if (position > first) {
        return position - Math.trunc(margin / 100 * percent);
      }
    }

    return position;
  }

  public getPositionByIndex(indexTag: number, scroll: number, direction: boolean, viewport: number): ListPosition {
    const naturalIndex: number = this.getNaturalIndex(indexTag, scroll, viewport);
    const position: number = (naturalIndex * this.params.itemSize)
      + this.getAppendSpace(indexTag, naturalIndex, scroll, direction, viewport)
      + this.params.paddingIndent - scroll;

    const active: boolean = this.params.itemCenter
      ? (position > this.startLeftPosition && position < this.startRightPosition)
      : (position > this.startLeftPosition && position < (this.first + this.params.itemSize));

    const percent: number = this.getPercent(active, position, direction);
    const fixPosition: number = this.getFixPosition(active, position, percent, direction);

    return {
      index: naturalIndex,
      position: fixPosition,
      percent,
      active,
    };
  }

  public getSlice(items: unknown[], scroll: number, viewport: number): ListSlice {
    const numItems: number = this.getNumItems(viewport);
    const startIndex: number = this.getStartIndex(scroll);
    const endIndex: number = startIndex + numItems;
    const numOverlap: number = startIndex % numItems;

    const sliced: unknown[] = Helpers.sliceArray(items, startIndex, endIndex, DUMMY, this.params.headersDummy);
    const shifted: unknown[] = Helpers.shiftArray(sliced, numOverlap);

    return {
      items: shifted,
      indexTags: shifted.map((_item: unknown, index: number): number => index),
    };
  }

  public getIndexByPosition(position: number, direction: boolean): number {
    return direction ? Math.ceil(position / this.params.itemSize) : Math.trunc(position / this.params.itemSize);
  }
}
