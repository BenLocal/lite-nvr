export default {
  extends: ['stylelint-config-standard', 'stylelint-config-standard-vue'],
  overrides: [
    {
      files: ['**/*.vue'],
      customSyntax: 'postcss-html',
    },
  ],
  rules: {
    'selector-pseudo-class-no-unknown': [
      true,
      {
        ignorePseudoClasses: ['deep', 'global', 'slotted'],
      },
    ],
    'declaration-property-value-disallowed-list': {
      '/^background(-color)?$/': [
        '/^#fff(?:fff)?$/i',
        '/^white$/i',
        '/^rgb\\(\\s*255\\s*,\\s*255\\s*,\\s*255\\s*\\)$/i',
      ],
    },
  },
}
