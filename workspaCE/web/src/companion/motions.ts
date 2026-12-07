// Процедурные позы и движения аватара: углы (радианы, Эйлер XYZ) нормализованных костей VRM.
// Нормализованная поза three-vrm одна для VRM 0.x и 1.0: модель смотрит на +Z, левая рука
// персонажа вдоль +X. Чистая математика без three.js (тест: companion.test.ts); `stage.ts`
// смешивает эти позы с покоем. Идеи покоя — ChatVRM и AIRI (MIT), код свой.
//
// Знаки, чтобы не путаться: рука вниз — левая z −1,2, правая z +1,2; рука вперёд — левая y < 0,
// правая y > 0; бедро вперёд — upperLeg x < 0, колено сгибается — lowerLeg x > 0.
export * from './motions/types.ts';
export * from './motions/idle.ts';
export * from './motions/blend.ts';
export * from './motions/registry.ts';
