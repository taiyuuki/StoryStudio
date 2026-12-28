import tyk from '@taiyuuki/eslint-config'

export default tyk({
    ts:    true,
    vue:   true,
    rules: {
        'no-console':                                 'off',
        'vue/no-v-html':                              'off',
        'vue/block-tag-newline': 'off',
    },
}, { ignores: ['*.md'] })
