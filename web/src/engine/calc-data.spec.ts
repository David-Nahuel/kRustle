import { describe, expect, it } from 'vitest';

import {
  battleAbility,
  battleForme,
  emptyStats,
  getAbility,
  getItem,
  getMove,
  getSpecies,
  megaStonesFor,
  previewSpecies,
} from './champions';
import { calcDamage } from './damage';

const sps = (partial: Partial<ReturnType<typeof emptyStats>>) => ({ ...emptyStats(), ...partial });

describe('novedades de M-D en la calculadora', () => {
  it('conoce los Pokémon, objetos, movimientos y habilidades nuevos', () => {
    for (const name of ['Heatran', 'Latias', 'Latios', 'Regieleki', 'Tatsugiri-Droopy']) {
      expect(getSpecies(name)?.name).toBe(name);
    }
    expect(getSpecies('Heatran')?.baseStats.spa).toBe(130);
    for (const name of ['Assault Vest', 'Choice Specs', 'Weakness Policy', 'Heatranite']) {
      expect(getItem(name)?.name).toBe(name);
    }
    expect(getMove('Magma Storm')?.basePower).toBe(100);
    expect(getAbility('Special Order')?.name).toBe('Special Order');
    // Lo que ya tenía la librería sigue igual.
    expect(getSpecies('Garchomp')?.otherFormes).toEqual(['Garchomp-Mega', 'Garchomp-Mega-Z']);
  });

  it('megaevoluciona con las piedras nuevas y con su habilidad de Champions', () => {
    expect(megaStonesFor('Latias')).toEqual(['Latiasite']);
    expect(battleForme('Heatran', 'Heatranite')).toBe('Heatran-Mega');
    expect(battleAbility('Heatran', 'Heatranite', 'Flash Fire')).toBe('Water Compaction');
    expect(battleForme('Tatsugiri-Droopy', 'Tatsugirinite')).toBe('Tatsugiri-Droopy-Mega');
    expect(battleAbility('Tatsugiri', 'Tatsugirinite', 'Commander')).toBe('Special Order');
    expect(getSpecies('Tatsugiri')?.otherFormes).toContain('Tatsugiri-Curly-Mega');
  });

  it('las megas nuevas se ven como su forma base en team preview', () => {
    expect(previewSpecies('Latios-Mega')).toBe('Latios');
    expect(previewSpecies('Tatsugiri-Stretchy-Mega')).toBe('Tatsugiri-Stretchy');
    expect(previewSpecies('Tatsugiri-Curly-Mega')).toBe('Tatsugiri');
  });

  it('calcula el daño con ellos', () => {
    const heatran = {
      species: 'Heatran',
      ability: 'Flash Fire',
      nature: 'Modest',
      sps: sps({ spa: 32 }),
    };
    const regice = { species: 'Regice', nature: 'Calm', sps: sps({ hp: 32 }) };
    const result = calcDamage(heatran, { ...regice, item: 'Assault Vest' }, 'Magma Storm');
    // Fuego contra Hielo: superefectivo, y con STAB.
    expect(result?.minPercent).toBeGreaterThan(50);
    expect(result?.description).toContain('Heatran');
  });
});
